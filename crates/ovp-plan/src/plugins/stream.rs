//! Stateless effects may opt in with an entry ending in _stream or _stream_rgba16.
//! Only one request is in flight per worker. A failed exchange retires the process.
use super::*;
use serde_json::json;
use std::io::{BufRead, BufReader};
use std::sync::mpsc::{sync_channel, SyncSender};

#[derive(Default)]
pub(crate) struct WorkerPool(BTreeMap<String, Worker>);

impl WorkerPool {
    #[cfg(test)]
    pub(super) fn check_lifecycle(&mut self) {
        let worker = self.0.values_mut().next().unwrap();
        assert_eq!(worker.serial, 7); // handshake, two configurations, one drain and three frames
        worker.drain().unwrap();
        worker.request(json!({"op":"close"}), Vec::new()).unwrap();
        worker.healthy = false;
    }
    pub fn process(
        &mut self,
        plugin: &VerifiedPlugin,
        w: u32,
        h: u32,
        pixels: &[u8],
        params: &BTreeMap<String, Value>,
        ms: u64,
    ) -> OvpResult<Vec<u8>> {
        let count = check_frame(plugin, w, h, pixels)?;
        let entry = plugin.manifest.entry.component.trim_end_matches("_rgba16");
        if !entry.ends_with("_stream") {
            return legacy_frame(plugin, w, h, pixels, params, ms);
        }
        let key = &plugin.package_hash;
        let timeout = Duration::from_millis(ms.clamp(50, 30000));
        if !self.0.contains_key(key) {
            if self.0.len() >= 8 {
                self.0.pop_first();
            }
            self.0.insert(key.clone(), Worker::start(plugin, timeout)?);
        }
        let worker = self.0.get_mut(key).unwrap();
        let format = if plugin.wide_frames() {
            "rgba16le-linear-rec709"
        } else {
            "rgba8-srgb"
        };
        let config = json!({"op":"configure","format":format,"width":w,"height":h,"params":params});
        let result = (|| {
            if worker.config != config {
                if !worker.config.is_null() {
                    worker.drain()?;
                }
                worker.request(config.clone(), Vec::new())?;
                worker.config = config;
            }
            worker.request(json!({"op":"process","bytes":count}), pixels.to_vec())
        })();
        if result.is_err() {
            self.0.remove(key);
        }
        result
    }
}

type Exchange = (Value, Vec<u8>, SyncSender<OvpResult<Vec<u8>>>);

struct Worker {
    child: std::process::Child,
    tx: SyncSender<Exchange>,
    config: Value,
    serial: u64,
    timeout: Duration,
    healthy: bool,
}

fn crash() -> OvpError {
    OvpError::new(
        ErrorCode::WorkerCrash,
        "Invalid or timed out effect worker response",
    )
}

impl Worker {
    fn start(plugin: &VerifiedPlugin, timeout: Duration) -> OvpResult<Self> {
        let mut child = spawn_worker(plugin)?;
        let mut input = child.stdin.take().ok_or_else(crash)?;
        let mut output = BufReader::new(child.stdout.take().ok_or_else(crash)?);
        let (tx, rx) = sync_channel::<Exchange>(1);
        // This thread owns both pipes, so the deadline also covers a blocked write.
        std::thread::spawn(move || {
            for (header, mut data, reply) in rx {
                let result = (|| {
                    writeln!(input, "{header}").map_err(io)?;
                    input.write_all(&data).map_err(io)?;
                    input.flush().map_err(io)?;
                    let mut line = Vec::new();
                    output
                        .by_ref()
                        .take(4097)
                        .read_until(b'\n', &mut line)
                        .map_err(io)?;
                    if line.len() > 4096 || line.last() != Some(&b'\n') {
                        return Err(crash());
                    }
                    let ack: Value = serde_json::from_slice(&line).map_err(|_| crash())?;
                    if ack["version"] != 3
                        || ack["id"] != header["id"]
                        || ack["op"] != header["op"]
                        || ack["ok"] != true
                        || ack["bytes"] != data.len() as u64
                    {
                        return Err(crash());
                    }
                    if header["op"] == "handshake"
                        && (ack["deterministic"] != true
                            || ack["latency"] != 0
                            || ack["dependencies"] != json!([0, 0]))
                    {
                        return Err(crash());
                    }
                    output.read_exact(&mut data).map_err(io)?;
                    Ok(data)
                })();
                if reply.send(result).is_err() {
                    break;
                }
            }
        });
        let mut worker = Self {
            child,
            tx,
            config: Value::Null,
            serial: 0,
            timeout,
            healthy: true,
        };
        worker.request(
            json!({"op":"handshake","effect":plugin.manifest.id,
                              "effectVersion":plugin.manifest.version}),
            Vec::new(),
        )?;
        Ok(worker)
    }

    fn request(&mut self, mut header: Value, data: Vec<u8>) -> OvpResult<Vec<u8>> {
        self.healthy = false;
        self.serial += 1;
        header["id"] = json!(self.serial);
        header["version"] = json!(3);
        let (tx, rx) = sync_channel(1);
        self.tx.try_send((header, data, tx)).map_err(|_| crash())?;
        let result = rx.recv_timeout(self.timeout).map_err(|_| crash())??;
        self.healthy = true;
        Ok(result)
    }

    fn drain(&mut self) -> OvpResult<()> {
        self.request(json!({"op":"drain"}), Vec::new()).map(drop)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.timeout = self.timeout.min(Duration::from_millis(250));
        if self.healthy && self.drain().is_ok() {
            let _ = self.request(json!({"op":"close"}), Vec::new());
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
