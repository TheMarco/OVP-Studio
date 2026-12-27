//! Merge only the ovp-studio entry into the client's user-level config.
//! Never return file contents or parser diagnostics (other entries may contain secrets).
use super::*;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use toml_edit::{DocumentMut, Item, Table};

const SERVER: &str = "ovp-studio";
fn invalid(msg: &str) -> OvpError {
    OvpError::new(ErrorCode::InvalidInput, msg)
}
fn io(e: std::io::Error) -> OvpError {
    OvpError::new(
        ErrorCode::IoFailure,
        format!("Couldn’t update the agent settings. {e}"),
    )
}

pub fn configure(client: &str, install: bool) -> OvpResult<bool> {
    let home = dirs::home_dir().ok_or_else(|| invalid("Cannot find your home folder."))?;
    let path = match client {
        "desktop" => dirs::config_dir()
            .ok_or_else(|| invalid("Cannot find your settings folder."))?
            .join("Claude/claude_desktop_config.json"),
        "claude" => std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or(home)
            .join(".claude.json"),
        "cursor" => home.join(".cursor/mcp.json"),
        "codex" => std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".codex"))
            .join("config.toml"),
        _ => return Err(invalid("Choose a supported agent.")),
    };
    let binary = std::env::current_exe()
        .map_err(io)?
        .with_file_name(format!("ovp-mcp{}", std::env::consts::EXE_SUFFIX));
    #[cfg(unix)]
    let executable = binary.metadata().is_ok_and(|m| m.mode() & 0o111 != 0);
    #[cfg(windows)]
    let executable = true;
    if !binary.is_file() || !executable {
        return Err(invalid(
            "Open the full OVP Studio app to connect an agent. Its bridge is missing.",
        ));
    }
    if binary.to_string_lossy().contains("/AppTranslocation/")
        || binary.starts_with("/Volumes")
            && binary.to_string_lossy().starts_with("/Volumes/OVP Studio ")
    {
        return Err(invalid(
            "Move OVP Studio to Applications and open it there before connecting an agent.",
        ));
    }
    update(
        &path,
        binary
            .to_str()
            .ok_or_else(|| invalid("Use an application path with valid text."))?,
        install,
    )
}

fn merge_json(input: &str, cmd: &str) -> OvpResult<Option<String>> {
    let bad = || invalid("The existing JSON settings need repair. Nothing was changed.");
    let mut root = if input.trim().is_empty() {
        json!({})
    } else {
        parse_strict_json(input).map_err(|_| bad())?
    };
    let servers = root
        .as_object_mut()
        .ok_or_else(bad)?
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(bad)?;
    let entry = json!({"command":cmd,"args":["--stdio"]});
    if servers.get(SERVER) == Some(&entry) {
        return Ok(None);
    }
    servers.insert(SERVER.to_owned(), entry);
    Ok(Some(
        serde_json::to_string_pretty(&root).map_err(|_| bad())? + "\n",
    ))
}
fn merge_toml(input: &str, cmd: &str) -> OvpResult<Option<String>> {
    let bad = || invalid("The existing Codex settings need repair. Nothing was changed.");
    let mut doc = input.parse::<DocumentMut>().map_err(|_| bad())?;
    let servers = doc
        .entry("mcp_servers")
        .or_insert(Item::Table(Table::new()));
    let inline = servers.is_inline_table();
    let servers = servers.as_table_like_mut().ok_or_else(bad)?;
    if let Some(entry) = servers.get(SERVER).and_then(Item::as_table_like) {
        if entry.get("command").and_then(Item::as_str) == Some(cmd)
            && entry
                .get("args")
                .and_then(Item::as_array)
                .is_some_and(|args| {
                    args.len() == 1 && args.get(0).and_then(|v| v.as_str()) == Some("--stdio")
                })
            && entry.get("enabled").and_then(Item::as_bool) != Some(false)
            && !entry.contains_key("url")
        {
            return Ok(None);
        }
    }
    let mut entry = Table::new();
    entry["command"] = toml_edit::value(cmd);
    let mut args = toml_edit::Array::new();
    args.push("--stdio");
    entry["args"] = toml_edit::value(args);
    let item = if inline {
        toml_edit::value(entry.into_inline_table())
    } else {
        Item::Table(entry)
    };
    servers.insert(SERVER, item);
    let output = doc.to_string();
    output.parse::<DocumentMut>().map_err(|_| bad())?;
    Ok(Some(output))
}

#[cfg(unix)]
fn regular_settings(_path: &Path, meta: &fs::Metadata) -> bool {
    meta.is_file() && meta.nlink() == 1 && meta.uid() == unsafe { libc::geteuid() }
}

#[cfg(windows)]
fn regular_settings(path: &Path, meta: &fs::Metadata) -> bool {
    use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT,
    };
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return false;
    }
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is live and the output points to an initialized struct.
    unsafe {
        GetFileInformationByHandle(file.as_raw_handle(), &mut info) != 0 && info.nNumberOfLinks == 1
    }
}

fn update(path: &Path, command: &str, install: bool) -> OvpResult<bool> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("Missing settings folder."))?;
    let toml = path.extension().is_some_and(|ext| ext == "toml");
    let original = match path.symlink_metadata() {
        Ok(meta) if !regular_settings(path, &meta) => return Err(invalid(
            "These settings are linked or managed by another account. Use a regular settings file.",
        )),
        Ok(_) => Some(fs::read_to_string(path).map_err(io)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(io(e)),
    };
    let input = original
        .as_deref()
        .unwrap_or("")
        .trim_start_matches('\u{feff}');
    let change = if toml {
        merge_toml(input, command)?
    } else {
        merge_json(if original.is_some() { input } else { "{}" }, command)?
    };
    let Some(output) = change else {
        return Ok(true);
    };
    if !install {
        return Ok(false);
    }
    fs::create_dir_all(parent).map_err(io)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).map_err(io)?;
    #[cfg(unix)]
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(io)?;
    tmp.write_all(output.as_bytes()).map_err(io)?;
    tmp.as_file().sync_all().map_err(io)?;
    if let Some(before) = original {
        if !regular_settings(path, &path.symlink_metadata().map_err(io)?)
            || fs::read_to_string(path).map_err(io)? != before
        {
            return Err(invalid(
                "The settings changed during setup. Close the agent and try again.",
            ));
        }
        let mut backup = tempfile::NamedTempFile::new_in(parent).map_err(io)?;
        backup.write_all(before.as_bytes()).map_err(io)?;
        backup.as_file().sync_all().map_err(io)?;
        let mut name = path.as_os_str().to_owned();
        name.push(format!(
            ".ovp-{}.bak",
            &ovp_format::sha256_hex(before.as_bytes())[..16]
        ));
        let dest = std::path::PathBuf::from(name);
        if let Err(e) = backup.persist_noclobber(&dest) {
            if e.error.kind() != std::io::ErrorKind::AlreadyExists
                || dest.is_symlink()
                || fs::read(&dest).map_err(io)? != before.as_bytes()
            {
                return Err(io(e.error));
            }
        }
        tmp.persist(path).map_err(|e| io(e.error))?;
    } else {
        tmp.persist_noclobber(path).map_err(|e| io(e.error))?;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    const CMD: &str = "/Applications/OVP Studio.app/Contents/MacOS/ovp-mcp";
    #[test]
    fn install_preserves_other_clients_and_is_idempotent() {
        let temp = tempfile::tempdir().unwrap();
        for name in [
            "claude_desktop_config.json",
            ".claude.json",
            "mcp.json",
            "config.toml",
        ] {
            let path = temp.path().join(name);
            let toml = name == "config.toml";
            assert!(!update(&path, CMD, false).unwrap());
            assert!(!path.exists());
            let original = if toml {
                "# keep this\nmodel = 'test'\n[mcp_servers.other]\ncommand = 'ok'\n[mcp_servers.ovp-studio]\nargs = ['--pairing-id','old']\n"
            } else {
                r#"{"theme":"dark","mcpServers":{"other":{"command":"ok"},"ovp-studio":{"args":["--project","old"]}}}"#
            };
            fs::write(&path, original).unwrap();
            assert!(update(&path, CMD, true).unwrap());
            let output = fs::read_to_string(&path).unwrap();
            assert!(!output.contains("old"));
            if toml {
                let doc = output.parse::<DocumentMut>().unwrap();
                assert!(output.contains("# keep this"));
                assert_eq!(doc["model"].as_str(), Some("test"));
                assert_eq!(doc["mcp_servers"]["other"]["command"].as_str(), Some("ok"));
                assert_eq!(
                    doc["mcp_servers"][SERVER]["args"][0].as_str(),
                    Some("--stdio")
                );
            } else {
                let doc: Value = serde_json::from_str(&output).unwrap();
                assert_eq!(doc["theme"], "dark");
                assert_eq!(doc["mcpServers"]["other"]["command"], "ok");
                assert_eq!(
                    doc["mcpServers"][SERVER],
                    json!({"command":CMD,"args":["--stdio"]})
                );
            }
            assert!(update(&path, CMD, false).unwrap());
            assert!(update(&path, CMD, true).unwrap());
            assert_eq!(output, fs::read_to_string(&path).unwrap());
        }
    }
    #[test]
    fn bom_config_keeps_existing_servers_and_an_exact_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let before = "\u{feff}{\"mcpServers\":{\"existing\":{\"command\":\"keep\"}}}";
        fs::write(&path, before).unwrap();
        update(&path, "/app/ovp-mcp", true).unwrap();
        let doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(doc["mcpServers"]["existing"]["command"], "keep");
        let backup = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|s| s == "bak"))
            .unwrap();
        assert_eq!(fs::read(backup).unwrap(), before.as_bytes());
    }

    #[test]
    fn malformed_and_linked_settings_are_never_overwritten() {
        let temp = tempfile::tempdir().unwrap();
        for (name, raw) in [
            ("demo.json", r#"{"mcpServers":[]}"#),
            ("broken.json", "bad"),
            ("config.toml", "mcp_servers = 1"),
        ] {
            let path = temp.path().join(name);
            fs::write(&path, raw).unwrap();
            assert!(update(&path, CMD, true).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), raw);
        }
        let link = temp.path().join("linked.json");
        let source = temp.path().join("source.json");
        fs::write(&source, "{}").unwrap();
        #[cfg(windows)]
        fs::hard_link(&source, &link).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&source, &link).unwrap();
        assert!(update(&link, CMD, true).is_err());
        assert_eq!(fs::read_to_string(&source).unwrap(), "{}");
    }
}
