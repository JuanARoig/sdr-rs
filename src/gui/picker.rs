//! Desktop platform pickers. Paths are returned as data, never interpolated into scripts.
use super::*;
#[cfg(not(target_os = "android"))]
fn pick(folder: bool) -> std::io::Result<Option<String>> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let out = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            if folder {
                "POSIX path of (choose folder)"
            } else {
                "POSIX path of (choose file)"
            },
        ])
        .output()?;
    #[cfg(windows)]
    let out=Command::new("powershell.exe").args(["-NoProfile","-STA","-Command",if folder{
        "Add-Type -AssemblyName System.Windows.Forms; [Console]::OutputEncoding=[Text.Encoding]::UTF8; $d=New-Object Windows.Forms.FolderBrowserDialog; if($d.ShowDialog() -eq 'OK'){$d.SelectedPath}"
    }else{
        "Add-Type -AssemblyName System.Windows.Forms; [Console]::OutputEncoding=[Text.Encoding]::UTF8; $d=New-Object Windows.Forms.OpenFileDialog; if($d.ShowDialog() -eq 'OK'){$d.FileName}"
    }]).output()?;
    #[cfg(not(any(windows, target_os = "macos")))]
    let out = {
        let mut dialog = Command::new("zenity");
        dialog.arg("--file-selection");
        if folder {
            dialog.arg("--directory");
        }
        dialog.output().or_else(|_| {
            Command::new("kdialog")
                .arg(if folder {
                    "--getexistingdirectory"
                } else {
                    "--getopenfilename"
                })
                .output()
        })?
    };
    let s = String::from_utf8_lossy(&out.stdout)
        .trim_end_matches(['\r', '\n'])
        .trim_start_matches('\u{feff}')
        .to_owned();
    Ok((out.status.success() && !s.is_empty()).then_some(s))
}
pub(super) fn browse(ui: &mut egui::Ui, path: &mut String, folder: bool) -> bool {
    #[cfg(target_os = "android")]
    let _ = (ui, path, folder);
    #[cfg(not(target_os = "android"))]
    if ui
        .push_id(ui.next_auto_id(), |ui| ui.small_button("Browse…"))
        .inner
        .clicked()
    {
        match pick(folder) {
            Ok(Some(p)) => {
                *path = p;
                return true;
            }
            Err(e) => {
                ui.label(format!("File picker unavailable: {e}"));
            }
            _ => {}
        }
    }
    false
}

#[cfg(not(target_os = "android"))]
pub(super) fn lists() -> std::io::Result<Vec<PathBuf>> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let out = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            r#"set files to choose file of type {"public.json"} with multiple selections allowed
set resultText to ""
repeat with f in files
set resultText to resultText & POSIX path of f & linefeed
end repeat
return resultText"#,
        ])
        .output()?;
    #[cfg(windows)]
    let out=Command::new("powershell.exe").args(["-NoProfile","-STA","-Command","Add-Type -AssemblyName System.Windows.Forms; [Console]::OutputEncoding=[Text.Encoding]::UTF8; $d=New-Object Windows.Forms.OpenFileDialog; $d.Multiselect=$true; $d.Filter='JSON|*.json'; if($d.ShowDialog() -eq 'OK'){$d.FileNames}"]).output()?;
    #[cfg(not(any(windows, target_os = "macos")))]
    let out = Command::new("zenity")
        .args([
            "--file-selection",
            "--multiple",
            "--separator=\n",
            "--file-filter=*.json",
        ])
        .output()
        .or_else(|_| {
            Command::new("kdialog")
                .args([
                    "--getopenfilename",
                    ".",
                    "*.json",
                    "--multiple",
                    "--separate-output",
                ])
                .output()
        })?;
    if !out.status.success() {
        return Ok(vec![]);
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect())
}
