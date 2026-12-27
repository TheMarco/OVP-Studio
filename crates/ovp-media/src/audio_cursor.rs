//! Job-local decoder reuse. No file handles survive the playback or bounce.
use super::*;
use std::{collections::VecDeque, path::PathBuf, ptr::NonNull};

extern "C" {
    fn ovp_audio_cursor_open(
        path: *const std::os::raw::c_char,
        stream: i32,
        start: i64,
        realtime: i32,
        out: *mut *mut c_void,
        mono: *mut i32,
    ) -> i32;
    fn ovp_audio_cursor_read(
        cursor: *mut c_void,
        left: *mut f32,
        right: *mut f32,
        count: i64,
    ) -> i64;
    fn ovp_audio_cursor_close(cursor: *mut c_void);
}

struct Cursor {
    raw: NonNull<c_void>,
    path: PathBuf,
    stream: i32,
    mono: bool,
    position: i64,
    tail: AudioBuffer48k,
}

// The FFmpeg contexts have a single owner. Playback moves it to the refill
// thread after priming the first window. Every read needs exclusive access.
unsafe impl Send for Cursor {}

impl Drop for Cursor {
    fn drop(&mut self) {
        unsafe { ovp_audio_cursor_close(self.raw.as_ptr()) };
    }
}

fn error(path: &Path, code: i64) -> OvpError {
    OvpError::new(
        ErrorCode::MediaMissing,
        format!("Cannot decode audio in {} (rc={code})", path.display()),
    )
}

impl Cursor {
    fn open(path: &Path, stream: i32, start: i64, realtime: bool) -> OvpResult<Self> {
        let name = CString::new(path.to_string_lossy().as_bytes())
            .map_err(|_| OvpError::new(ErrorCode::InvalidInput, "path contains NUL"))?;
        let mut raw = std::ptr::null_mut();
        let mut mono = 0;
        let rc = unsafe {
            ovp_audio_cursor_open(
                name.as_ptr(),
                stream,
                start,
                realtime.into(),
                &mut raw,
                &mut mono,
            )
        };
        Ok(Self {
            raw: NonNull::new(raw).ok_or_else(|| error(path, rc.into()))?,
            path: path.to_owned(),
            stream,
            mono: mono != 0,
            position: start,
            tail: AudioBuffer48k::silence(0),
        })
    }

    fn read(&mut self, start: i64, count: i64) -> OvpResult<AudioBuffer48k> {
        let n = usize::try_from(count)
            .ok()
            .filter(|&n| n <= isize::MAX as usize / 4)
            .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "Audio window too large"))?;
        let mut out = AudioBuffer48k::silence(n);
        out.is_mono = self.mono;
        // Adjacent mixer windows overlap for interpolation and WSOLA.
        let back = (self.position - start) as usize;
        let from = self.tail.len() - back;
        let copied = back.min(n);
        out.left[..copied].copy_from_slice(&self.tail.left[from..from + copied]);
        out.right[..copied].copy_from_slice(&self.tail.right[from..from + copied]);
        if copied == n {
            return Ok(out);
        }
        let got = unsafe {
            ovp_audio_cursor_read(
                self.raw.as_ptr(),
                out.left[copied..].as_mut_ptr(),
                out.right[copied..].as_mut_ptr(),
                (n - copied) as i64,
            )
        };
        if got < 0 {
            return Err(error(&self.path, got));
        }
        self.position = self
            .position
            .checked_add(got)
            .ok_or_else(|| OvpError::new(ErrorCode::NumberRange, "Audio position overflow"))?;
        let len = copied + got as usize;
        out.left.truncate(len);
        out.right.truncate(len);
        let keep = 2 * ovp_audio::halo_for_speed(ovp_audio::MAX_SPEED) as usize + 4;
        let offset = len.saturating_sub(keep);
        self.tail.left.clear();
        self.tail.right.clear();
        self.tail.left.extend_from_slice(&out.left[offset..]);
        self.tail.right.extend_from_slice(&out.right[offset..]);
        Ok(out)
    }
}

#[derive(Default)]
pub(super) struct Windows {
    cursors: VecDeque<Cursor>,
    realtime: bool,
    #[cfg(test)]
    pub(super) opens: usize,
}

impl Windows {
    pub(super) fn playback() -> Self {
        Self {
            realtime: true,
            ..Self::default()
        }
    }
    // Only used inside one immutable project's mix. The caller verifies the
    // current file against its pinned hash before every mix interval.
    pub(super) fn read(
        &mut self,
        path: &Path,
        stream: i32,
        start: i64,
        count: i64,
    ) -> OvpResult<AudioBuffer48k> {
        let hit = self.cursors.iter().position(|c| {
            c.path == path
                && c.stream == stream
                && (c.position - c.tail.len() as i64..=c.position).contains(&start)
        });
        let mut cursor = if let Some(i) = hit {
            self.cursors.remove(i).unwrap()
        } else {
            #[cfg(test)]
            {
                self.opens += 1;
            }
            if self.cursors.len() == 16 {
                self.cursors.pop_back();
            }
            Cursor::open(path, stream, start, self.realtime)?
        };
        let result = cursor.read(start, count)?;
        self.cursors.push_front(cursor);
        Ok(result)
    }
}
