"""A disconnected export must not silently drop a native-only semantic analysis."""
import pytest

from app.workflow.runtime.plan import compile_workflow


@pytest.mark.parametrize("mode", ["auto", "reference"])
def test_semantic_review_needs_native_runtime(mode):
    graph = {"nodes": [{"node_type": "semantic_embedding", "node_id": "model"}], "edges": []}
    with pytest.raises(ValueError, match="语义分析需要 Rust"):
        compile_workflow(graph, None, {"execution_mode": mode})
