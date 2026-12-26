import numpy as np
import pytest
from scipy.sparse import csr_matrix

from app.analysis import topics
from app.analysis.keywords import TfidfAnalysisBundle


def test_small_exact_factorization_returns_finite_scores():
    matrix = csr_matrix([[0.6, 0.8, 0.0], [0.6, 0.8, 0.0], [0.0, 0.0, 1.0]])
    bundle = TfidfAnalysisBundle(["a", "b", "c"], ["one", "two", "three"], matrix)
    with np.errstate(invalid="raise"):
        model, scores, lookup = topics._fit_topic_model(bundle, {"topic_model_k": 2})
    assert np.isfinite(model.reconstruction_err_) and np.isfinite(scores).all()
    assert len(lookup) == 2 and bundle.matrix is matrix


def test_nonfinite_topic_weights_are_not_published(monkeypatch):
    class BadModel:
        def __init__(self, **_):
            self.components_ = np.ones((1, 2))

        def fit_transform(self, matrix):
            return np.full((len(matrix), 1), np.nan)

    monkeypatch.setattr(topics, "NMF", BadModel)
    with pytest.raises(ValueError, match="非有限权重"):
        topics._fit_topic_model(TfidfAnalysisBundle(["a"], ["one", "two"], csr_matrix([[1.0, 0.0]])), {})
