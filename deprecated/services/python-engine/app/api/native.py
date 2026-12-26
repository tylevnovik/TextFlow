"""Local native client protocol. One child, one writer, no listening socket.

Frames are UTF-8 JSON lines. A request produces progress events followed by
exactly one result/error with the same id. EOF is an orderly shutdown.
"""
from __future__ import annotations

import json
import threading
from typing import Any, TextIO

from .actions.dispatcher import execute_action
from .actions.experiments import action_run_experiment_matrix
from .actions.workflows import action_run_workflow
from .actions.support import ProgressCallback, ensure_bootstrap_project, notify
from .native_tools import desktop_tools
from ..domain.common import json_ready
from ..domain.import_profiles import default_import_template
from ..storage.projects import compact_results_bundle, load_workspace_index
from ..workflow.registry import node_catalog_response

PROFILES = ("generic", "literature", "wos", "scopus", "patent", "incopat", "business_reserved")


def dictionary_summary(dictionary_set: dict) -> dict:
    return {
        "collections": {
            kind: {
                **collection,
                "tables": [
                    {**{k: v for k, v in table.items() if k != "entries"},
                     "entry_count": len(table.get("entries", []))}
                    for table in collection["tables"]
                ],
            }
            for kind, collection in dictionary_set["collections"].items()
        }
    }


def workspace(progress: ProgressCallback | None = None) -> dict:
    snapshot = execute_action("load-workspace", {}, progress)
    project = snapshot.get("current_project")
    if project:
        project["dictionary_set"] = dictionary_summary(project["dictionary_set"])
        project["result_counts"] = {
            k: len(v) for k, v in project["results"].items() if isinstance(v, list)
        }
        project["results"] = compact_results_bundle(project["results"])
        project.pop("incremental_state", None)
    snapshot.pop("selected_run", None)
    snapshot["profiles"] = [default_import_template(key) for key in PROFILES]
    return snapshot


def dispatch(action: str, payload: dict, progress: ProgressCallback) -> Any:
    if action == "native-index":
        notify(progress, 0.12, "正在检查工作区")
        ensure_bootstrap_project()
        index = load_workspace_index()
        notify(progress, 0.5, "正在加载节点目录")
        return {**index, **node_catalog_response(), "profiles": [default_import_template(k) for k in PROFILES]}
    if action == "load-workspace":
        return workspace(progress)
    if action in desktop_tools:
        return desktop_tools[action](payload, progress)
    if action == "run-workflow":
        result = action_run_workflow(payload, progress, with_project=False)
        return {"run_id": result["run"]["run_id"]}
    if action == "run-experiment-matrix":
        result = action_run_experiment_matrix(payload, progress, with_project=False)
        return {"run_ids": [r["run_id"] for r in result["runs"]]}
    result = execute_action(action, payload, progress)
    # Mutations are followed by a fresh workspace read by the caller. Never
    # send back a second copy of a project, corpus or complete dictionary.
    if action == "list-project-templates":
        return [{k: r.get(k) for k in ("id", "name", "description", "source_profile")} for r in result]
    if action == "save-project-template":
        return {"id": result["id"], "name": result["name"]}
    if action in {"create-review-task", "resolve-review-task", "save-experiment-spec",
                  "import-project-files",
                  "import-dictionary-sheet", "apply-review-resolution"}:
        return {k: v for k, v in result.items() if k in {
            "imported_documents", "skipped_rows", "validation_issues", "task", "experiment", "table_id"
        }}
    return result


def serve_stdio(source: TextIO, output: TextIO) -> None:
    lock = threading.Lock()

    def send(event: str, data: Any) -> None:
        frame = json.dumps({"id": request_id, "event": event, "data": json_ready(data)},
                           ensure_ascii=False, allow_nan=False, separators=(",", ":"))
        with lock:
            output.write(frame + "\n")
            output.flush()

    def report(progress: float, message: str, detail: dict | None = None) -> None:
        send("progress", {"progress": progress, "message": message, "detail": detail})

    for line in source:
        request_id = None
        try:
            request = json.loads(line)
            request_id = request["id"]
            payload = request.get("payload", {})
            if not isinstance(payload, dict):
                raise ValueError("请求参数必须是对象")
            result = dispatch(request["action"], payload, report)
            send("result", result)
        except BrokenPipeError:
            return
        except Exception as exc:
            send("error", str(exc) or type(exc).__name__)
