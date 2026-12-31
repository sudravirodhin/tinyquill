use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
    REG_VALUE_TYPE,
};

const RUN_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "TinyQuill";

fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Format the quoted executable command line stored in `HKCU\...\Run`.
pub fn format_run_command(exe_path: &Path) -> String {
    format!("\"{}\"", exe_path.display())
}

/// Check whether `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\TinyQuill` is set.
pub fn is_enabled() -> bool {
    let subkey = wide(RUN_SUBKEY);
    let value = wide(VALUE_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut val_type = REG_VALUE_TYPE::default();
        let mut cb_data = 0u32;
        let status = RegQueryValueExW(
            hkey,
            PCWSTR(value.as_ptr()),
            None,
            Some(&mut val_type),
            None,
            Some(&mut cb_data),
        );
        let _ = RegCloseKey(hkey);
        status.is_ok() && val_type == REG_SZ && cb_data > 2
    }
}

/// Enable or disable starting TinyQuill on Windows login via `HKCU\...\Run`.
pub fn set_enabled(enable: bool) -> Result<(), String> {
    let subkey = wide(RUN_SUBKEY);
    let value = wide(VALUE_NAME);
    unsafe {
        if enable {
            let exe = std::env::current_exe()
                .map_err(|e| format!("failed to resolve current executable: {e}"))?;
            let cmd = format_run_command(&exe);
            let wide_cmd = wide(&cmd);
            let bytes = std::slice::from_raw_parts(
                wide_cmd.as_ptr() as *const u8,
                wide_cmd.len() * std::mem::size_of::<u16>(),
            );

            let mut hkey = HKEY::default();
            let create_res = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            );
            if create_res.is_err() {
                return Err(format!("RegCreateKeyExW failed: {:?}", create_res));
            }
            let set_res = RegSetValueExW(
                hkey,
                PCWSTR(value.as_ptr()),
                0,
                REG_SZ,
                Some(bytes),
            );
            let _ = RegCloseKey(hkey);
            if set_res.is_err() {
                return Err(format!("RegSetValueExW failed: {:?}", set_res));
            }
            Ok(())
        } else {
            let mut hkey = HKEY::default();
            let open_res = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            );
            if open_res == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            if open_res.is_err() {
                return Err(format!("RegOpenKeyExW failed: {:?}", open_res));
            }
            let del_res = RegDeleteValueW(hkey, PCWSTR(value.as_ptr()));
            let _ = RegCloseKey(hkey);
            if del_res == ERROR_FILE_NOT_FOUND || del_res.is_ok() {
                Ok(())
            } else {
                Err(format!("RegDeleteValueW failed: {:?}", del_res))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_run_command_quotes_paths_with_and_without_spaces() {
        assert_eq!(
            format_run_command(Path::new(r"C:\Apps\tinyquill.exe")),
            r#""C:\Apps\tinyquill.exe""#
        );
        assert_eq!(
            format_run_command(Path::new(r"C:\Program Files\TinyQuill\tinyquill.exe")),
            r#""C:\Program Files\TinyQuill\tinyquill.exe""#
        );
    }
}
