use super::*;
use crate::Entity;

fn prediction(values: Vec<f32>) -> Prediction {
    Prediction {
        values,
        tokens: 3,
        ..Default::default()
    }
}

fn skipped() -> Prediction {
    Prediction {
        tokens: MAX_TOKENS,
        truncated: true,
        ..Default::default()
    }
}

fn compact(dimensions: usize, truncated: bool, values: String) -> Reply {
    Reply::Vectors {
        dimensions,
        rows: vec![VectorMetadata {
            tokens: 4,
            truncated,
        }],
        values,
    }
}

#[test]
fn little_endian_round_trip_preserves_bits_and_skipped_positions() {
    let first = vec![1., -0., f32::from_bits(1)];
    let second = vec![f32::MIN, f32::MAX, -2.25];
    let reply = Reply::pack_vectors(
        vec![
            skipped(),
            prediction(first.clone()),
            skipped(),
            prediction(second.clone()),
        ],
        3,
    )
    .unwrap();
    let Reply::Vectors { values, .. } = &reply else {
        panic!()
    };
    let bytes = STANDARD.decode(values).unwrap();
    assert_eq!(bytes.len(), 24);
    assert_eq!(&bytes[..8], &[0, 0, 128, 63, 0, 0, 0, 128]);
    let rows = reply.into_predictions().unwrap();
    assert_eq!(rows.len(), 4);
    for i in [0, 2] {
        assert!(rows[i].truncated && rows[i].values.is_empty());
        assert_eq!(rows[i].tokens, MAX_TOKENS);
    }
    for (i, expected) in [(1, first), (3, second)] {
        assert!(!rows[i].truncated && rows[i].entities.is_empty());
        assert_eq!(rows[i].tokens, 3);
        assert!(
            rows[i]
                .values
                .iter()
                .zip(expected)
                .all(|(x, y)| x.to_bits() == y.to_bits())
        );
    }
    let only_skipped = Reply::pack_vectors(vec![skipped()], 1)
        .unwrap()
        .into_predictions()
        .unwrap();
    assert!(only_skipped[0].truncated && only_skipped[0].values.is_empty());
}

#[test]
fn boundaries_and_all_padding_widths_are_supported() {
    for width in [1, 2, 3, MAX_DIMENSIONS] {
        let row = prediction(vec![0.5; width]);
        let rows = Reply::pack_vectors(vec![row; MAX_GROUP_ROWS], width)
            .unwrap()
            .into_predictions()
            .unwrap();
        assert_eq!(rows.len(), MAX_GROUP_ROWS);
        assert_eq!(rows.last().unwrap().values, vec![0.5; width]);
    }
    for count in [0, MAX_GROUP_ROWS + 1] {
        let rows = vec![skipped(); count];
        assert!(Reply::pack_vectors(rows.clone(), 1).is_err());
        assert!(Reply::Predictions { rows }.into_predictions().is_err());
        let rows = (0..count)
            .map(|_| VectorMetadata {
                tokens: 1,
                truncated: true,
            })
            .collect();
        assert!(
            Reply::Vectors {
                dimensions: 1,
                rows,
                values: String::new()
            }
            .into_predictions()
            .is_err()
        );
    }
    for width in [0, MAX_DIMENSIONS + 1, usize::MAX] {
        assert!(Reply::pack_vectors(vec![skipped()], width).is_err());
        assert!(
            compact(width, true, String::new())
                .into_predictions()
                .is_err()
        );
    }
}

#[test]
fn rejects_nonfinite_values_invalid_tokens_and_extra_data() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let row = prediction(vec![bad]);
        assert!(Reply::pack_vectors(vec![row.clone()], 1).is_err());
        assert!(
            Reply::Predictions { rows: vec![row] }
                .into_predictions()
                .is_err()
        );
        assert!(
            compact(1, false, STANDARD.encode(bad.to_le_bytes()))
                .into_predictions()
                .is_err()
        );
    }
    for tokens in [0, MAX_TOKENS + 1, usize::MAX] {
        let row = Prediction {
            tokens,
            ..skipped()
        };
        assert!(Reply::pack_vectors(vec![row], 1).is_err());
        let mut response = compact(1, true, String::new());
        let Reply::Vectors { rows, .. } = &mut response else {
            panic!()
        };
        rows[0].tokens = tokens;
        assert!(response.into_predictions().is_err());
    }
    assert!(Reply::pack_vectors(vec![prediction(vec![1.])], 2).is_err());
    let invalid = Prediction {
        values: vec![1.],
        ..skipped()
    };
    assert!(Reply::pack_vectors(vec![invalid.clone()], 1).is_err());
    assert!(
        Reply::Predictions {
            rows: vec![invalid]
        }
        .into_predictions()
        .is_err()
    );
    assert!(
        compact(1, true, STANDARD.encode([0; 4]))
            .into_predictions()
            .is_err()
    );
    for data in [
        String::new(),
        "!!!!!!!!".into(),
        STANDARD.encode([0; 5]),
        STANDARD.encode([0; 8]),
    ] {
        assert!(compact(1, false, data).into_predictions().is_err());
    }
    // 7 and 8 bytes serialize to the same number of base64 characters.
    assert!(
        compact(2, false, STANDARD.encode([0; 7]))
            .into_predictions()
            .is_err()
    );
}

#[test]
fn plain_predictions_check_every_non_truncated_width() {
    let reply = |rows| Reply::Predictions { rows }.into_predictions();
    let a = prediction(vec![1., 0.]);
    let b = prediction(vec![0., 1.]);
    assert!(reply(vec![skipped(), a.clone(), skipped(), b]).is_ok());
    assert!(reply(vec![a, skipped(), prediction(vec![1.])]).is_err());
    assert!(reply(vec![prediction(vec![1.; MAX_DIMENSIONS + 1])]).is_err());
}

#[test]
fn only_plain_predictions_can_contain_entities() {
    let entity = Entity {
        start: 0,
        end: 3,
        label: "LOC".into(),
        score: 0.8,
    };
    let mut row = Prediction {
        entities: vec![entity],
        ..prediction(vec![])
    };
    let plain = Reply::Predictions {
        rows: vec![row.clone()],
    }
    .into_predictions()
    .unwrap();
    assert_eq!(plain[0].entities[0].label, "LOC");
    row.values = vec![1.];
    assert!(Reply::pack_vectors(vec![row.clone()], 1).is_err());
    assert!(
        Reply::Predictions { rows: vec![row] }
            .into_predictions()
            .is_err()
    );
    assert!(
        Reply::Error {
            message: "failure".into()
        }
        .into_predictions()
        .is_err()
    );
}
