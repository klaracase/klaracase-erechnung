// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    use std::env;
    use std::fs;
    use std::process::ExitCode;

    use klaracase_erechnung::{
        check_iban_mod97, validate_hybrid_pdf, validate_xml, Ampel, ValidationError,
    };
    use serde::Serialize;

    #[derive(Serialize)]
    struct CliError<'a> {
        ok: bool,
        ampel: Ampel,
        error: &'a ValidationError,
    }

    #[derive(Serialize)]
    struct IbanResult<'a> {
        iban: &'a str,
        valid: bool,
    }

    fn run() -> ExitCode {
        let args: Vec<String> = env::args().skip(1).collect();
        if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
            eprintln!(
                "Usage:\n  klaracase-erechnung --xml <path>\n  klaracase-erechnung --pdf <path> [--visual-text-file <path>]\n  klaracase-erechnung --check-iban <iban>"
            );
            return ExitCode::from(2);
        }

        let mut xml_path: Option<String> = None;
        let mut pdf_path: Option<String> = None;
        let mut visual_text_path: Option<String> = None;
        let mut check_iban: Option<String> = None;

        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--xml" => {
                    i += 1;
                    xml_path = args.get(i).cloned();
                }
                "--pdf" => {
                    i += 1;
                    pdf_path = args.get(i).cloned();
                }
                "--visual-text-file" => {
                    i += 1;
                    visual_text_path = args.get(i).cloned();
                }
                "--check-iban" => {
                    i += 1;
                    check_iban = args.get(i).cloned();
                }
                other => {
                    eprintln!("Unknown argument: {other}");
                    return ExitCode::from(2);
                }
            }
            i += 1;
        }

        if let Some(iban) = check_iban {
            let valid = check_iban_mod97(&iban);
            let res = IbanResult { iban: &iban, valid };
            println!(
                "{}",
                serde_json::to_string(&res).expect("serialize iban result")
            );
            return if valid {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            };
        }

        if let Some(path) = xml_path {
            let bytes = match fs::read(&path) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("Failed to read XML file {path}: {e}");
                    return ExitCode::from(2);
                }
            };
            return match validate_xml(&bytes) {
                Ok(report) => {
                    println!(
                        "{}",
                        serde_json::to_string(&report).expect("serialize report")
                    );
                    if report.ok {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(err) => {
                    let env = CliError {
                        ok: false,
                        ampel: Ampel::Red,
                        error: &err,
                    };
                    println!("{}", serde_json::to_string(&env).expect("serialize error"));
                    ExitCode::from(1)
                }
            };
        }

        if let Some(path) = pdf_path {
            let pdf_bytes = match fs::read(&path) {
                Ok(b) => b,
                Err(e) => {
                    eprintln!("Failed to read PDF file {path}: {e}");
                    return ExitCode::from(2);
                }
            };
            let visual_text = if let Some(vpath) = visual_text_path {
                match fs::read_to_string(&vpath) {
                    Ok(t) => Some(t),
                    Err(e) => {
                        eprintln!("Failed to read visual text file {vpath}: {e}");
                        return ExitCode::from(2);
                    }
                }
            } else {
                None
            };
            return match validate_hybrid_pdf(&pdf_bytes, visual_text.as_deref()) {
                Ok(report) => {
                    println!(
                        "{}",
                        serde_json::to_string(&report).expect("serialize report")
                    );
                    if report.ok {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(err) => {
                    let env = CliError {
                        ok: false,
                        ampel: Ampel::Red,
                        error: &err,
                    };
                    println!("{}", serde_json::to_string(&env).expect("serialize error"));
                    ExitCode::from(1)
                }
            };
        }

        eprintln!("Specify one of --xml, --pdf, or --check-iban");
        ExitCode::from(2)
    }

    std::process::exit(if run() == ExitCode::SUCCESS { 0 } else { 1 });
}
