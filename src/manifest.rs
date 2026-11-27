use std::ffi::CString;
use std::fs;
use std::path::PathBuf;

use crate::openvr::{OpenVr, OpenVrError};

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
      "is_dashboard_overlay": false,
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

pub fn register_autolaunch() -> Result<PathBuf, String> {
    let path = manifest_path()?;
    if !path.exists() {
        fs::write(&path, MANIFEST_JSON)
            .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    }

    let path_str = path
        .to_str()
        .ok_or_else(|| "manifest path is not valid UTF-8".to_string())?;
    let path_c = CString::new(path_str).map_err(|_| "manifest path contains NUL".to_string())?;

    let vr = OpenVr::init_utility().map_err(format_openvr_err)?;
    vr.add_application_manifest(path_c.as_bytes_with_nul(), false)
        .map_err(format_openvr_err)?;
    vr.set_application_auto_launch(APP_KEY_Z, true)
        .map_err(format_openvr_err)?;
    vr.shutdown();
    Ok(path)
}

pub fn unregister_autolaunch() -> Result<PathBuf, String> {
    let path = manifest_path()?;
    let path_str = path
        .to_str()
        .ok_or_else(|| "manifest path is not valid UTF-8".to_string())?;
    let path_c = CString::new(path_str).map_err(|_| "manifest path contains NUL".to_string())?;

    let vr = OpenVr::init_utility().map_err(format_openvr_err)?;
    let _ = vr.set_application_auto_launch(APP_KEY_Z, false);
    vr.remove_application_manifest(path_c.as_bytes_with_nul())
        .map_err(format_openvr_err)?;
    vr.shutdown();
    Ok(path)
}

fn format_openvr_err(err: OpenVrError) -> String {
    match err {
        OpenVrError::LibraryNotFound => "openvr_api library not found".to_string(),
        OpenVrError::MissingSymbol => "missing OpenVR entry point symbol".to_string(),
        OpenVrError::InitFailed(code) => format!("VR_InitInternal failed (EVRInitError {code})"),
        OpenVrError::InterfaceFailed(code) => {
            format!("VR_GetGenericInterface failed (code {code})")
        }
        OpenVrError::SettingsError(code) => format!("OpenVR settings error ({code})"),
        OpenVrError::ApplicationError(code) => {
            format!("OpenVR application manifest error ({code})")
        }
    }
}
