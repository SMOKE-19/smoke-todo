use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use smoke_todo_core::verifier;
use std::{
    io::{Read, Write},
    path::Path,
};

const HELP: &str = "\
Smoke Todo verifier protocol v1

USAGE:
  smoke-todo-verifier init DIRECTORY --python ABSOLUTE_INTERPRETER
  smoke-todo-verifier validate-plugin DIRECTORY
  smoke-todo-verifier validate-request DIRECTORY REQUEST.json
  smoke-todo-verifier validate-report REQUEST.json REPORT.json
  smoke-todo-verifier run DIRECTORY REQUEST.json --output NEW_RUN_DIRECTORY
  smoke-todo-verifier schema manifest|request|report|specification
  smoke-todo-verifier example

`example` is a native example plugin: reads stdin and checks inputs.file against
params.min_bytes. Set manifest runtime=native, entrypoint to this executable and
args=[\"example\"]. It uses no Python or LLM.

Commands emit JSON on stdout; diagnostics go to stderr.
Exit 0 = successful command/execution, including FAIL and UNKNOWN reports.
Exit 1 = validation, runtime or protocol error. No command modifies task status.
Every command accepts --help. `run` requires a new run directory.
";

fn main() {
    if let Err(error) = run() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let known = [
        "init",
        "validate-plugin",
        "validate-request",
        "validate-report",
        "run",
        "schema",
        "example",
    ];
    if args.is_empty()
        || args.first().is_some_and(|s| s == "--help" || s == "-h")
        || (known.contains(&args[0].as_str()) && args.iter().any(|s| s == "--help" || s == "-h"))
    {
        print!("{HELP}");
        return Ok(());
    }
    let text = |index: usize| {
        args.get(index)
            .map(String::as_str)
            .context("Missing argument; use --help")
    };
    let value = match args[0].as_str() {
        "init" if args.len() == 4 && text(2)? == "--python" => {
            verifier::init_python(Path::new(text(1)?), Path::new(text(3)?))?;
            json!({"directory":text(1)?})
        }
        "validate-plugin" if args.len() == 2 => {
            let root = Path::new(text(1)?);
            json!({"manifest":verifier::load_plugin(root)?,"digest":verifier::package_digest(root)?})
        }
        "validate-request" if args.len() == 3 => {
            let root = Path::new(text(1)?);
            let request = serde_json::from_value(verifier::read_json(Path::new(text(2)?))?)?;
            verifier::validate_request(root, &verifier::load_plugin(root)?, &request)?;
            json!({"valid":true})
        }
        "validate-report" if args.len() == 3 => {
            let request = serde_json::from_value(verifier::read_json(Path::new(text(1)?))?)?;
            verifier::validate_report(&request, &verifier::read_json(Path::new(text(2)?))?)?;
            json!({"valid":true})
        }
        "run" if args.len() == 5 && text(3)? == "--output" => {
            let root = Path::new(text(1)?);
            let mut request: verifier::Request =
                serde_json::from_value(verifier::read_json(Path::new(text(2)?))?)?;
            verifier::validate_request(root, &verifier::load_plugin(root)?, &request)?;
            let destination = Path::new(text(4)?);
            ensure!(!destination.exists(), "Run directory already exists");
            std::fs::create_dir_all(destination.join("outputs"))?;
            request.output_dir = destination
                .join("outputs")
                .canonicalize()?
                .to_string_lossy()
                .into_owned();
            let result = verifier::execute(root, &request, || false)?;
            println!("{}", serde_json::to_string(&result)?);
            ensure!(result.error.is_none(), "Verifier execution failed");
            return Ok(());
        }
        "schema" if args.len() == 2 => {
            let source = match text(1)? {
                "manifest" => verifier::MANIFEST_SCHEMA,
                "request" => verifier::REQUEST_SCHEMA,
                "report" => verifier::REPORT_SCHEMA,
                "specification" => verifier::SPEC_SCHEMA,
                _ => bail!("Unknown schema; use --help"),
            };
            serde_json::from_str(source)?
        }
        "example" if args.len() == 1 => {
            let mut bytes = Vec::new();
            std::io::stdin()
                .take(verifier::MAX_JSON + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= verifier::MAX_JSON,
                "Request too large"
            );
            let request: verifier::Request = serde_json::from_slice(&bytes)?;
            verifier::validate_document(verifier::REQUEST_SCHEMA, &json!(request))?;
            let (verdict, observations) = if let Some(input) = request.inputs.get("file") {
                let size = std::fs::metadata(&input.path)?.len();
                let minimum = request.params["min_bytes"]
                    .as_u64()
                    .context("params.min_bytes is required")?;
                (
                    if size >= minimum { "PASS" } else { "FAIL" },
                    json!({"size_bytes":size}),
                )
            } else {
                ("UNKNOWN", json!({}))
            };
            json!({"protocol_version":1,"run_id":request.run_id,"verdict":verdict,
                "summary":"File size check; input named file is required.",
                "observations":observations,"findings":[],"artifacts":[]})
        }
        _ => bail!("Unknown command or invalid arguments; use --help"),
    };
    writeln!(std::io::stdout(), "{}", serde_json::to_string(&value)?)?;
    Ok(())
}
