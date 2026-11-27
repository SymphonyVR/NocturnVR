use std::process::ExitCode;

use crate::{ipc, manifest};

pub fn print_help() {
    println!(
        "NocturnVR control CLI\n\n\
         USAGE:\n\
         \tnocturnctl <COMMAND>\n\n\
         COMMANDS:\n\
         \tstatus                           Show active lighting mode, CCT, luminance, and SteamVR status\n\
         \tmode <auto|day|evening|night|sleep|off>\n\
         \t                                 Switch lighting mode on the running daemon\n\
         \tset <cct> [lum]                  Set custom CCT (1667..25000 K) and luminance (0.05..1.0)\n\
         \tregister | --register            Register nocturnvr.vrmanifest with SteamVR auto-launch\n\
         \tunregister | --unregister        Remove nocturnvr.vrmanifest from SteamVR\n\
         \tquit                             Restore neutral display gains and stop the daemon\n\
         \thelp | --help                    Show this help message"
    );
}

pub fn run_cli_from_env() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    run_cli(&args)
}

pub fn run_cli(args: &[String]) -> ExitCode {
    if args.is_empty() {
        print_help();
        return ExitCode::SUCCESS;
    }

    let cmd = args[0].as_str();
    match cmd {
        "help" | "-h" | "--help" => {
            print_help();
            ExitCode::SUCCESS
        }
        "status" => dispatch_ipc("STATUS"),
        "mode" => {
            let Some(mode) = args.get(1) else {
                eprintln!("error: missing mode argument (auto|day|evening|night|sleep|off)");
                return ExitCode::from(2);
            };
            dispatch_ipc(&format!("MODE {mode}"))
        }
        "set" => {
            let Some(cct) = args.get(1) else {
                eprintln!("error: usage: set <cct> [lum]");
                return ExitCode::from(2);
            };
            if let Some(lum) = args.get(2) {
                dispatch_ipc(&format!("SET {cct} {lum}"))
            } else {
                dispatch_ipc(&format!("SET {cct}"))
            }
        }
        "register" | "--register" => match manifest::register_autolaunch() {
            Ok(path) => {
                println!(
                    "Registered {} (app_key: nocturn.vr.daemon) with SteamVR auto-launch.",
                    path.display()
                );
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::from(1)
            }
        },
        "unregister" | "--unregister" => match manifest::unregister_autolaunch() {
            Ok(path) => {
                println!("Unregistered {} from SteamVR.", path.display());
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("error: {err}");
                ExitCode::from(1)
            }
        },
        "quit" => dispatch_ipc("QUIT"),
        other => {
            eprintln!("error: unknown command '{other}'");
            print_help();
            ExitCode::from(2)
        }
    }
}

fn dispatch_ipc(line: &str) -> ExitCode {
    match ipc::send_command(line) {
        Ok(resp) => {
            if let Some(err) = resp.strip_prefix("ERR ") {
                eprintln!("error: {err}");
                ExitCode::from(1)
            } else {
                println!("{resp}");
                ExitCode::SUCCESS
            }
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_command_returns_success() {
        assert_eq!(run_cli(&["--help".to_string()]), ExitCode::SUCCESS);
    }
}
