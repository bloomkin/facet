use crate::Viewer;
use objc2_app_kit::NSAlertFirstButtonReturn;
use objc2_foundation::NSString;
use rune::MenuItem;
use std::{fs, io, process::Command};

const PATH: &str = "/usr/local/bin/facet";
const LAUNCHER: &str = r#"#!/bin/sh
exec /usr/bin/open -b io.github.timwedde.facet -- "$@"
"#;

fn installed() -> bool {
    fs::symlink_metadata(PATH).is_ok_and(|m| m.is_file() && m.len() == LAUNCHER.len() as u64)
        && fs::read(PATH).is_ok_and(|bytes| bytes == LAUNCHER.as_bytes())
}

pub fn menu_item() -> MenuItem<Viewer> {
    let remove = installed();
    let action = if remove { "Uninstall" } else { "Install" };
    MenuItem::with_action(
        format!("{action} Command Line Tool…"),
        move |viewer, _| {
            let detail = if remove {
                format!("Remove {PATH}? Your models and Facet will stay in place.")
            } else {
                format!(
                    "Install {PATH} to open models from Terminal with commands like “facet model.stl”."
                )
            };
            let prompt = super::dialog(&format!("{action} the facet command?"), &detail);
            prompt.addButtonWithTitle(&NSString::from_str(action));
            prompt.addButtonWithTitle(&NSString::from_str("Cancel"));
            if prompt.runModal() == NSAlertFirstButtonReturn {
                if let Err(error) = change(remove) {
                    super::alert("Couldn’t change the facet command", &error.to_string());
                }
                super::refresh_launcher(viewer);
            }
        },
    )
}

fn change(remove: bool) -> io::Result<()> {
    let action = if remove { "remove" } else { "install" };
    let args = [include_str!("cli.sh"), PATH, LAUNCHER, action];
    let mut result = Command::new("/bin/sh").arg("-c").args(args).output()?;
    if result.status.code() == Some(77) {
        // Use the system authorization dialog only for a protected installation directory.
        result = Command::new("/usr/bin/osascript")
            .args([
                "-e",
                r#"on run argv
                set cmd to "/bin/sh -c"
                repeat with arg in argv
                    set cmd to cmd & " " & quoted form of arg
                end repeat
                try
                    do shell script cmd with administrator privileges
                on error number -128
                    return
                end try
            end run"#,
            ])
            .args(args)
            .output()?;
    }
    if !result.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&result.stderr).trim().to_owned(),
        ));
    }
    Ok(())
}
