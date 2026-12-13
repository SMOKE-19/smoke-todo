"""Smoke Todo protocol v1 example. No third-party dependency or LLM required."""
import json
import os
import sys

request = json.load(sys.stdin)
source = request["inputs"].get("file")
if source is None:
    verdict, summary, observations = "UNKNOWN", "Input named 'file' is required.", {}
else:
    size = os.path.getsize(source["path"])
    verdict = "PASS" if size >= request["params"]["min_bytes"] else "FAIL"
    summary, observations = "Compared file size with min_bytes.", {"size_bytes": size}

json.dump({
    "protocol_version": 1,
    "run_id": request["run_id"],
    "verdict": verdict,
    "summary": summary,
    "observations": observations,
    "findings": [],
    "artifacts": [],
}, sys.stdout, ensure_ascii=False)
