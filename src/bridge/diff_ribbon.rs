//! Reads the `neovide.diff_ribbons` message. A diff plugin sends it to draw curved bands
//! between two windows shown side by side, linking each changed block on the left to the
//! matching block on the right.

use rmpv::Value;

/// One band between matching blocks. Rows count text rows from the top of each window's
/// text, below its winbar. Equal top and bottom rows mean the side has no lines, so the band
/// shrinks to the underline of the row above.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffRibbon {
    /// Packed as 0xRRGGBB.
    pub color: u32,
    pub left_top: f32,
    pub left_bottom: f32,
    pub right_top: f32,
    pub right_bottom: f32,
}

/// The bands between two neighboring windows. The ids name Neovim windows in the message,
/// and the editor swaps them for grid ids before the renderer gets them.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffRibbonPair {
    pub left: u64,
    pub right: u64,
    /// First buffer line (1 based) each window showed when the plugin measured the rows. The
    /// editor uses it to move the rows by what the window scrolled since then.
    pub left_topline: u64,
    pub right_topline: u64,
    /// Columns covered, centered on the separator between both windows.
    pub columns: u32,
    /// From 0 to 1.
    pub opacity: f32,
    /// Stacking order among floating windows, as for a float with this zindex.
    pub zindex: u64,
    pub ribbons: Vec<DiffRibbon>,
}

/// Every pair to draw. An empty list removes all bands.
pub fn parse_diff_ribbons(arguments: &[Value]) -> Option<Vec<DiffRibbonPair>> {
    let [Value::Array(pairs)] = arguments else {
        return None;
    };

    pairs.iter().map(parse_pair).collect()
}

fn parse_pair(value: &Value) -> Option<DiffRibbonPair> {
    let ribbons = field(value, "ribbons")?.as_array()?;

    Some(DiffRibbonPair {
        left: field(value, "left")?.as_u64()?,
        right: field(value, "right")?.as_u64()?,
        left_topline: field(value, "left_topline")?.as_u64()?,
        right_topline: field(value, "right_topline")?.as_u64()?,
        columns: field(value, "columns")?.as_u64()? as u32,
        opacity: number(value, "opacity")?.clamp(0.0, 1.0),
        zindex: field(value, "zindex")?.as_u64()?,
        ribbons: ribbons.iter().map(parse_ribbon).collect::<Option<_>>()?,
    })
}

fn parse_ribbon(value: &Value) -> Option<DiffRibbon> {
    Some(DiffRibbon {
        color: field(value, "color")?.as_u64()? as u32,
        left_top: number(value, "left_top")?,
        left_bottom: number(value, "left_bottom")?,
        right_top: number(value, "right_top")?,
        right_bottom: number(value, "right_bottom")?,
    })
}

fn field<'a>(map: &'a Value, name: &str) -> Option<&'a Value> {
    map.as_map()?.iter().find(|(key, _)| key.as_str() == Some(name)).map(|(_, value)| value)
}

/// Lua sends whole numbers as integers and others as floats, so both are accepted.
fn number(map: &Value, name: &str) -> Option<f32> {
    let value = field(map, name)?;
    value
        .as_f64()
        .or_else(|| value.as_i64().map(|number| number as f64))
        .map(|number| number as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(entries: Vec<(&str, Value)>) -> Value {
        Value::Map(entries.into_iter().map(|(key, value)| (Value::from(key), value)).collect())
    }

    fn ribbon_value() -> Value {
        map(vec![
            ("color", Value::from(0x112233)),
            ("left_top", Value::from(-2)),
            ("left_bottom", Value::from(3)),
            ("right_top", Value::from(1.5)),
            ("right_bottom", Value::from(1.5)),
        ])
    }

    #[test]
    fn parses_pairs_with_integer_and_float_rows() {
        let pair = map(vec![
            ("left", Value::from(1000)),
            ("right", Value::from(1001)),
            ("left_topline", Value::from(10)),
            ("right_topline", Value::from(12)),
            ("columns", Value::from(4)),
            ("opacity", Value::from(1)),
            ("zindex", Value::from(45)),
            ("ribbons", Value::Array(vec![ribbon_value()])),
        ]);

        let pairs = parse_diff_ribbons(&[Value::Array(vec![pair])]).unwrap();

        assert_eq!(
            pairs,
            vec![DiffRibbonPair {
                left: 1000,
                right: 1001,
                left_topline: 10,
                right_topline: 12,
                columns: 4,
                opacity: 1.0,
                zindex: 45,
                ribbons: vec![DiffRibbon {
                    color: 0x112233,
                    left_top: -2.0,
                    left_bottom: 3.0,
                    right_top: 1.5,
                    right_bottom: 1.5,
                }],
            }]
        );
    }

    #[test]
    fn empty_list_clears_and_bad_input_is_rejected() {
        assert_eq!(parse_diff_ribbons(&[Value::Array(vec![])]), Some(vec![]));
        assert_eq!(parse_diff_ribbons(&[]), None);
        assert_eq!(parse_diff_ribbons(&[Value::Array(vec![map(vec![])])]), None);
    }
}
