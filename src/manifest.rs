use std::ffi::CString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::openvr::{OpenVr, steamvr_config_dir};

pub const APP_KEY: &str = "nocturn.vr.daemon";
pub const APP_KEY_Z: &[u8] = b"nocturn.vr.daemon\0";
pub const MANIFEST_FILENAME: &str = "nocturnvr.vrmanifest";

const MANIFEST_JSON: &str = r#"{
  "source": "builtin",
  "applications": [
    {
      "app_key": "nocturn.vr.daemon",
      "launch_type": "binary",
      "binary_path_windows": "nocturnvr.exe",
      "binary_path_linux": "nocturnvr",
      "arguments": "--autolaunch",
      "is_dashboard_overlay": true,
      "autolaunch": true,
      "strings": {
        "en_us": {
          "name": "NocturnVR",
          "description": "Zero-overhead circadian display filter and VR sleep daemon for SteamVR"
        }
      }
    }
  ]
}
"#;

pub fn manifest_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("failed to locate executable: {e}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| "executable has no parent directory".to_string())?;
    Ok(dir.join(MANIFEST_FILENAME))
}

pub fn steamvr_config_dir_path() -> Option<PathBuf> {
    let mut buf = [0u8; 512];
    let len = steamvr_config_dir(&mut buf)?;
    let s = core::str::from_utf8(&buf[..len]).ok()?;
    Some(PathBuf::from(s))
}

fn write_file_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data).map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("failed to rename {} -> {}: {e}", tmp.display(), path.display())
    })
}

fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out
}

fn ends_with_icase(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    h.len() >= n.len() && h[h.len() - n.len()..].eq_ignore_ascii_case(n)
}

/// Structurally insert or remove a manifest path inside SteamVR's `appconfig.json`.
pub fn update_appconfig_json(
    existing: &str,
    manifest_filename: &str,
    add_path: Option<&str>,
) -> Result<String, String> {
    if existing.trim().is_empty() {
        return Ok(match add_path {
            Some(p) => format!(
                "{{\n   \"manifest_paths\" : [\n      \"{}\"\n   ]\n}}\n",
                escape_json_str(p)
            ),
            None => "{\n   \"manifest_paths\" : []\n}\n".to_string(),
        });
    }

    let key_idx = existing
        .find("\"manifest_paths\"")
        .ok_or_else(|| "appconfig.json missing \"manifest_paths\" key".to_string())?;
    let after_key = key_idx + "\"manifest_paths\"".len();
    let rel_open = existing[after_key..]
        .find('[')
        .ok_or_else(|| "appconfig.json missing '[' after \"manifest_paths\"".to_string())?;
    let array_open = after_key + rel_open;

    let bytes = existing.as_bytes();
    let mut i = array_open + 1;
    let mut in_string = false;
    let mut escaped = false;
    let mut str_start = 0usize;
    let mut entries: Vec<String> = Vec::new();
    let mut array_close = None;

    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
                let raw_entry = &existing[str_start..i];
                if !ends_with_icase(raw_entry, manifest_filename) {
                    entries.push(raw_entry.to_string());
                }
            }
        } else if b == b'"' {
            in_string = true;
            str_start = i + 1;
        } else if b == b']' {
            array_close = Some(i);
            break;
        }
        i += 1;
    }

    let array_close =
        array_close.ok_or_else(|| "appconfig.json unterminated \"manifest_paths\" array".to_string())?;

    if let Some(p) = add_path {
        entries.push(escape_json_str(p));
    }

    let mut out = String::with_capacity(existing.len() + 128);
    out.push_str(&existing[..array_open]);
    if entries.is_empty() {
        out.push_str("[]");
    } else {
        out.push_str("[\n");
        for (idx, entry) in entries.iter().enumerate() {
            out.push_str("      \"");
            out.push_str(entry);
            out.push('"');
            if idx + 1 < entries.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("   ]");
    }
    out.push_str(&existing[array_close + 1..]);
    Ok(out)
}

fn write_vrappconfig(config_dir: &Path, autolaunch: bool) -> Result<(), String> {
    let path = config_dir
        .join("vrappconfig")
        .join(format!("{APP_KEY}.vrappconfig"));
    let body = if autolaunch {
        "{\n   \"autolaunch\" : true,\n   \"last_launch_time\" : \"0\"\n}\n"
    } else {
        "{\n   \"autolaunch\" : false,\n   \"last_launch_time\" : \"0\"\n}\n"
    };
    write_file_atomic(&path, body.as_bytes())
}

fn update_steamvr_appconfig_files(manifest_path: Option<&Path>) -> Result<(), String> {
    let Some(config_dir) = steamvr_config_dir_path() else {
        return Err("could not locate SteamVR config directory from openvrpaths.vrpath".to_string());
    };
    write_vrappconfig(&config_dir, manifest_path.is_some())?;

    let appconfig_path = config_dir.join("appconfig.json");
    let existing = if appconfig_path.exists() {
        fs::read_to_string(&appconfig_path)
            .map_err(|e| format!("failed to read {}: {e}", appconfig_path.display()))?
    } else {
        String::new()
    };

    let add_str = match manifest_path {
        Some(p) => Some(
            p.to_str()
                .ok_or_else(|| "manifest path is not valid UTF-8".to_string())?,
        ),
        None => None,
    };

    let updated = update_appconfig_json(&existing, MANIFEST_FILENAME, add_str)?;
    write_file_atomic(&appconfig_path, updated.as_bytes())
}

/// Write `nocturnvr.vrmanifest` next to the binary, register it in SteamVR's `appconfig.json`
/// and `vrappconfig`, and notify a running SteamVR instance if present.
pub fn register_autolaunch() -> Result<PathBuf, String> {
    let path = manifest_path()?;
    write_file_atomic(&path, MANIFEST_JSON.as_bytes())?;

    let file_res = update_steamvr_appconfig_files(Some(&path));

    if let Some(path_str) = path.to_str()
        && let Ok(path_c) = CString::new(path_str)
        && let Ok(vr) = OpenVr::init_utility()
    {
        let _ = vr.add_application_manifest(path_c.as_bytes_with_nul(), false);
        let _ = vr.set_application_auto_launch(APP_KEY_Z, true);
        vr.shutdown();
    }

    file_res?;
    Ok(path)
}

/// Disable auto-launch and remove `nocturnvr.vrmanifest` from SteamVR.
pub fn unregister_autolaunch() -> Result<PathBuf, String> {
    let path = manifest_path()?;
    let file_res = update_steamvr_appconfig_files(None);

    if let Some(path_str) = path.to_str()
        && let Ok(path_c) = CString::new(path_str)
        && let Ok(vr) = OpenVr::init_utility()
    {
        let _ = vr.set_application_auto_launch(APP_KEY_Z, false);
        let _ = vr.remove_application_manifest(path_c.as_bytes_with_nul());
        vr.shutdown();
    }

    file_res?;
    Ok(path)
}

/// Automatically register `nocturnvr.vrmanifest` on first run if no `vrappconfig` exists yet,
/// while respecting the user's SteamVR startup toggle once already configured.
pub fn ensure_auto_installed() {
    let Some(config_dir) = steamvr_config_dir_path() else {
        return;
    };
    let vrappconfig_path = config_dir
        .join("vrappconfig")
        .join(format!("{APP_KEY}.vrappconfig"));
    if !vrappconfig_path.exists() {
        let _ = register_autolaunch();
    } else if let Ok(path) = manifest_path()
        && !path.exists()
    {
        let _ = write_file_atomic(&path, MANIFEST_JSON.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_APPCONFIG: &str = r#"{
   "manifest_paths" : [
      "E:\\Program Files (x86)\\Steam\\config\\steamapps.vrmanifest",
      "E:\\rust-projects\\VR-AutoSwapAudio\\target\\release\\vr-autoswapaudio.vrmanifest",
      "E:\\rust-projects\\VR-just-another-space-warp\\manifest\\nexashift.vrmanifest"
   ]
}
"#;

    #[test]
    fn adds_manifest_preserving_existing_entries() {
        let out = update_appconfig_json(
            SAMPLE_APPCONFIG,
            MANIFEST_FILENAME,
            Some(r"E:\rust-projects\NocturnVR\target\release\nocturnvr.vrmanifest"),
        )
        .unwrap();
        assert!(out.contains("steamapps.vrmanifest"));
        assert!(out.contains("vr-autoswapaudio.vrmanifest"));
        assert!(out.contains("nexashift.vrmanifest"));
        assert!(out.contains(r"E:\\rust-projects\\NocturnVR\\target\\release\\nocturnvr.vrmanifest"));
    }

    #[test]
    fn updates_moved_manifest_without_duplicates() {
        let first = update_appconfig_json(
            SAMPLE_APPCONFIG,
            MANIFEST_FILENAME,
            Some(r"C:\Old\nocturnvr.vrmanifest"),
        )
        .unwrap();
        let moved = update_appconfig_json(
            &first,
            MANIFEST_FILENAME,
            Some(r"D:\New\nocturnvr.vrmanifest"),
        )
        .unwrap();
        assert!(!moved.contains("Old"));
        assert_eq!(moved.matches("nocturnvr.vrmanifest").count(), 1);
        assert!(moved.contains(r"D:\\New\\nocturnvr.vrmanifest"));
    }

    #[test]
    fn unregisters_only_nocturnvr_entry() {
        let added = update_appconfig_json(
            SAMPLE_APPCONFIG,
            MANIFEST_FILENAME,
            Some(r"E:\rust-projects\NocturnVR\target\release\nocturnvr.vrmanifest"),
        )
        .unwrap();
        let removed = update_appconfig_json(&added, MANIFEST_FILENAME, None).unwrap();
        assert!(!removed.contains("nocturnvr.vrmanifest"));
        assert!(removed.contains("steamapps.vrmanifest"));
        assert!(removed.contains("vr-autoswapaudio.vrmanifest"));
        assert!(removed.contains("nexashift.vrmanifest"));
    }

    #[test]
    fn handles_empty_appconfig() {
        let out = update_appconfig_json("", MANIFEST_FILENAME, Some("/opt/nocturnvr/nocturnvr.vrmanifest"))
            .unwrap();
        assert!(out.contains("/opt/nocturnvr/nocturnvr.vrmanifest"));
    }
}
