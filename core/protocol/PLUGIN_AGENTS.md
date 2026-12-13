# Smoke Todo verifier authoring contract

- Implement a standalone verifier. Read exactly one UTF-8 JSON request from stdin and write exactly one JSON report to stdout. Logs go to stderr.
- Follow request.schema.json, report.schema.json and verifier.schema.json. Do not add task status or database writes.
- The runner owns job_id, spec_revision_id, check_id, run_id and immutable evidence digests. Echo run_id exactly.
- Declare parameter validation in input.schema.json; only local JSON Schema references are supported.
- Use inputs by name. Never modify input files. Write generated reports beneath output_dir and list portable relative artifact paths.
- Return PASS, FAIL or UNKNOWN. Missing/inadequate evidence is UNKNOWN. A negative business finding can still satisfy the assigned task.
- Exit 0 for a successfully executed check, including FAIL/UNKNOWN. Exceptions and nonzero exit codes are runtime errors, not failed business outcomes.
- v1 supports native executables and Python with an explicitly configured absolute interpreter path on the host. No automatic dependency installation or implicit WSL routing.
- Treat versions as immutable after registration. Bump version for code, dependencies or parameter contract changes. Do not include virtual environments in the package.
- Validate plugin, request and report with smoke-todo-verifier. Use `run` with a fresh output directory for a local fixture.
- Inspect `--help` for exact commands. Test PASS, FAIL, UNKNOWN, malformed output, timeout and nonzero exits as applicable.
