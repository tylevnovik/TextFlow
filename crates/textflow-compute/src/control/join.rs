//! Use the same keys, size checks, null policy and ordering as graph tables.
use crate::{
    RunControl,
    frame::{self, Frame},
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum JoinKind {
    #[default]
    Inner,
    Left,
    Right,
    Outer,
}
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Join {
    pub left_artifact: String,
    pub right_artifact: String,
    pub join_keys: Vec<String>,
    pub join_keys_text: String,
    pub join_type: JoinKind,
}
impl Join {
    pub(super) fn combine(
        &self,
        left: Vec<Value>,
        right: Vec<Value>,
        control: &RunControl,
    ) -> Result<Frame> {
        let cfg = serde_json::to_value(self)?;
        let source = |rows: Vec<Value>| {
            // The command wire does not carry a schema on a rowless port.
            let columns = if rows.is_empty() {
                frame::join_keys(&cfg)
            } else {
                vec![]
            };
            Frame::new(columns, rows)
        };
        frame::transform(
            "join_results",
            &cfg,
            &source(left)?,
            Some(&source(right)?),
            control,
        )
    }
    #[cfg(test)]
    fn apply(&self, left: &[Value], right: &[Value]) -> Result<Vec<Value>> {
        Ok(self
            .combine(left.to_vec(), right.to_vec(), &RunControl::default())?
            .rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_empty_input_preserves_the_requested_side_and_composite_keys() -> Result<()> {
        let rows = [
            json!({"term":"b","year":2024,"count":3}),
            json!({"term":"a","year":2025,"count":4}),
            json!({"term":"a","year":2024,"count":1}),
            json!({"term":"a","year":2024,"count":2}),
        ];
        let sorted = [&rows[2], &rows[3], &rows[1], &rows[0]];
        for kind in [
            JoinKind::Inner,
            JoinKind::Left,
            JoinKind::Right,
            JoinKind::Outer,
        ] {
            let cfg = Join {
                join_type: kind,
                join_keys: vec!["term".into(), "year".into()],
                ..Default::default()
            };
            assert!(cfg.apply(&[], &[])?.is_empty());
            let left = cfg.apply(&rows, &[])?;
            let right = cfg.apply(&[], &rows)?;
            match kind {
                JoinKind::Left => assert_eq!(left, rows),
                JoinKind::Right => assert_eq!(right, rows),
                JoinKind::Outer => {
                    assert_eq!(left.iter().collect::<Vec<_>>(), sorted);
                    assert_eq!(right, left);
                }
                JoinKind::Inner => {}
            }
            if matches!(kind, JoinKind::Inner | JoinKind::Right) {
                assert!(left.is_empty());
            }
            if matches!(kind, JoinKind::Inner | JoinKind::Left) {
                assert!(right.is_empty());
            }
        }
        let invalid = Join {
            join_type: JoinKind::Outer,
            join_keys_text: "missing".into(),
            ..Default::default()
        };
        assert!(invalid.apply(&rows, &[]).is_err());
        assert!(invalid.apply(&[], &rows).is_err());
        Ok(())
    }

    #[test]
    fn duplicate_nested_pairs_outer_fill_and_invalid_keys() -> Result<()> {
        let left = [
            json!({"id":3,"w":5}),
            json!({"id":3,"w":6}),
            json!({"id":2,"w":7}),
        ];
        let right = [
            json!({"id":3,"w":-1}),
            json!({"id":3,"w":-2}),
            json!({"id":1,"w":0}),
        ];
        let mut cfg = Join {
            join_keys_text: "id".into(),
            ..Default::default()
        };
        assert_eq!(cfg.apply(&left, &right)?.len(), 4);
        cfg.join_type = JoinKind::Outer;
        let r = cfg.apply(&left, &right)?;
        assert_eq!(r.len(), 6);
        assert_eq!(r[0], json!({"id":1,"w":null,"w_right":0}));
        assert_eq!(r[1], json!({"id":2,"w":7,"w_right":null}));
        assert_eq!(r[3], json!({"id":3,"w":5,"w_right":-2}));
        cfg.join_type = JoinKind::Right;
        assert_eq!(cfg.apply(&left, &right)?[1]["w"], 6);
        cfg.join_type = JoinKind::Left;
        assert_eq!(cfg.apply(&left, &right)?[4]["id"], 2);
        cfg.join_keys_text = "missing".into();
        assert!(cfg.apply(&left, &right).is_err());
        Ok(())
    }
}
