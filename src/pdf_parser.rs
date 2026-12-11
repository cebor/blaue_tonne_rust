use std::collections::HashMap;

use chrono::NaiveDate;
use pdf_oxide::PdfDocument;
use pdf_oxide::layout::TextSpan;

use crate::errors::PlanError;

const DATE_LENGTH: usize = 8;
const Y_TOLERANCE: f32 = 5.0;

/// One span of a row: its text and the horizontal centre of its box.
struct Cell {
    text: String,
    center_x: f32,
}

/// One reconstructed table row: its cells left to right, and the dates they carry.
struct Row {
    cells: Vec<Cell>,
    dates: Vec<NaiveDate>,
}

impl Row {
    fn has_dates(&self) -> bool {
        !self.dates.is_empty()
    }
}

/// Reconstruct the table rows of one page: spans grouped by proximity in Y
/// (within [`Y_TOLERANCE`]), sorted top-to-bottom then left-to-right.
///
/// PDF Y coordinates increase upward, hence the descending Y sort.
fn page_rows(doc: &PdfDocument, page_idx: usize) -> Result<Vec<Row>, PlanError> {
    let mut spans: Vec<TextSpan> = doc
        .extract_spans(page_idx)
        .map_err(|e| PlanError::failed(e.to_string()))?;

    spans.sort_by(|a, b| {
        b.bbox
            .y
            .total_cmp(&a.bbox.y)
            .then(a.bbox.x.total_cmp(&b.bbox.x))
    });

    let mut lines: Vec<(f32, Vec<Cell>)> = Vec::new();
    for span in spans {
        let y = span.bbox.y;
        let cell = Cell {
            center_x: span.bbox.x + span.bbox.width / 2.0,
            text: span.text,
        };
        if let Some((line_y, cells)) = lines.last_mut()
            && (y - *line_y).abs() <= Y_TOLERANCE
        {
            cells.push(cell);
            continue;
        }
        lines.push((y, vec![cell]));
    }
    Ok(lines
        .into_iter()
        .map(|(_, cells)| Row {
            dates: cells.iter().filter_map(|c| parse_date(&c.text)).collect(),
            cells,
        })
        .collect())
}

/// Parse a date from a cell string. The date is always the last 8 characters
/// in "dd.mm.yy" format (e.g. "06.01.26" or "Mo. 06.01.26" → "06.01.26").
fn parse_date(cell: &str) -> Option<NaiveDate> {
    let cell = cell.trim();
    // Byte offset of the 8th-from-last *character*; `None` if fewer than 8.
    // Counting bytes would split multi-byte text like "Größe" mid-character.
    let start = cell.char_indices().rev().nth(DATE_LENGTH - 1)?.0;
    NaiveDate::parse_from_str(&cell[start..], "%d.%m.%y").ok()
}

/// One district as a plan carries it.
#[derive(Debug, Clone)]
pub struct District {
    /// The name as printed, e.g. "Bad Aibling" — what `/docs` offers and what a
    /// human types. The index is keyed on its [`DistrictKey`].
    pub name: String,
    pub dates: Vec<NaiveDate>,
}

/// A district name in canonical form: whitespace stripped, lowercased, never empty.
///
/// District names in the PDF arrive as character fragments ("Bad Aibling" as
/// `["B", "ad", "A", "ib", "ling"]`), so the index is keyed on this form and can
/// only be looked up with it. Idempotent.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DistrictKey(String);

impl DistrictKey {
    /// `None` when nothing is left after stripping whitespace.
    pub fn new(name: &str) -> Option<Self> {
        let key: String = name
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect();
        (!key.is_empty()).then_some(Self(key))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The district a name row stands for. An entry is a name row sandwiched
/// between two date rows; dates on one side only mean a neighbour of the
/// table (the heading above the first district, the address line below the
/// last one).
fn sandwiched_district(above: &Row, row: &Row, below: &Row) -> Option<(DistrictKey, District)> {
    let is_entry = above.has_dates() && !row.has_dates() && below.has_dates();
    if !is_entry {
        return None;
    }
    // Cells join without a separator: a split name is split mid-word
    // ("Großkaro" + "linenfeld 1"), never at a space.
    let name = row
        .cells
        .iter()
        .map(|c| c.text.as_str())
        .collect::<String>()
        .trim()
        .to_string();
    let key = DistrictKey::new(&name)?;
    // Row above: first half of the year; row below: second half.
    let dates = above.dates.iter().chain(&below.dates).copied().collect();
    Some((key, District { name, dates }))
}

/// Read every district of a plan PDF in one pass, over every page of it.
///
/// Returns a map from each district's [`DistrictKey`] to the district. First
/// occurrence wins, so pages are read in order.
///
/// An entry is a row without dates of its own, between two rows that have them.
/// A page carrying no district table contributes nothing, which is why there is
/// no page selection to configure: the row shape is the filter.
pub fn index_districts(pdf_bytes: &[u8]) -> Result<HashMap<DistrictKey, District>, PlanError> {
    let (doc, page_count) = open_plan(pdf_bytes)?;

    let mut index: HashMap<DistrictKey, District> = HashMap::new();

    for page_idx in 0..page_count {
        let rows = page_rows(&doc, page_idx)?;
        for window in rows.windows(3) {
            let [above, row, below] = window else {
                continue;
            };
            if let Some((key, district)) = sandwiched_district(above, row, below) {
                index.entry(key).or_insert(district);
            }
        }
    }

    Ok(index)
}

/// Parse a plan PDF and count its pages.
fn open_plan(pdf_bytes: &[u8]) -> Result<(PdfDocument, usize), PlanError> {
    let doc = PdfDocument::from_bytes(pdf_bytes.to_vec())
        .map_err(|e| PlanError::failed(e.to_string()))?;
    let page_count = doc
        .page_count()
        .map_err(|e| PlanError::failed(format!("could not count the pages: {e}")))?;
    Ok((doc, page_count))
}

/// The number of a `"Zone N"` header cell: `"Zone 3"` → `"3"`. `None` for
/// anything else, including `"Zone"` alone and prose that mentions a zone.
fn zone_number(text: &str) -> Option<&str> {
    let number = text.trim().strip_prefix("Zone")?.trim();
    (!number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())).then_some(number)
}

/// One zone column of a header row and the dates collected under it.
struct ZoneColumn {
    number: String,
    center_x: f32,
    dates: Vec<NaiveDate>,
}

/// Read every zone of a Stadt plan PDF, over every page of it.
///
/// Zones are table columns: a header row carries `"Zone N"` cells, and the
/// date rows below it, up to the first row without dates, belong to it. Each
/// date goes to the header cell nearest to it by X (the first one on a tie).
/// The zone number is the entry's name. A column without dates is not indexed;
/// a page without a `Zone N` header contributes nothing. First occurrence wins.
pub fn index_zones(pdf_bytes: &[u8]) -> Result<HashMap<DistrictKey, District>, PlanError> {
    let (doc, page_count) = open_plan(pdf_bytes)?;

    let mut index: HashMap<DistrictKey, District> = HashMap::new();

    for page_idx in 0..page_count {
        let page = page_rows(&doc, page_idx)?;
        let mut rows = page.iter().peekable();
        while let Some(row) = rows.next() {
            let mut columns: Vec<ZoneColumn> = row
                .cells
                .iter()
                .filter_map(|c| {
                    Some(ZoneColumn {
                        number: zone_number(&c.text)?.to_string(),
                        center_x: c.center_x,
                        dates: Vec::new(),
                    })
                })
                .collect();
            if columns.is_empty() {
                continue;
            }

            while let Some(date_row) = rows.next_if(|r| r.has_dates()) {
                for cell in &date_row.cells {
                    let Some(date) = parse_date(&cell.text) else {
                        continue;
                    };
                    let x = cell.center_x;
                    if let Some(column) = columns
                        .iter_mut()
                        .min_by(|a, b| (a.center_x - x).abs().total_cmp(&(b.center_x - x).abs()))
                    {
                        column.dates.push(date);
                    }
                }
            }

            for column in columns {
                if column.dates.is_empty() {
                    continue;
                }
                let Some(key) = DistrictKey::new(&column.number) else {
                    continue;
                };
                index.entry(key).or_insert(District {
                    name: column.number,
                    dates: column.dates,
                });
            }
        }
    }

    Ok(index)
}

/// Which county area a plan covers, and so which layout its parser expects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Area {
    Landkreis,
    Stadt,
}

impl Area {
    /// `"landkreis"` / `"stadt"`: the plans.yaml key, and the `area` log field.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Landkreis => "landkreis",
            Self::Stadt => "stadt",
        }
    }

    /// [`index_districts`] for Landkreis, [`index_zones`] for Stadt.
    pub fn index_plan(self, pdf_bytes: &[u8]) -> Result<HashMap<DistrictKey, District>, PlanError> {
        match self {
            Self::Landkreis => index_districts(pdf_bytes),
            Self::Stadt => index_zones(pdf_bytes),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_date_exact_length() {
        let result = parse_date("06.01.26");
        assert_eq!(result, Some(NaiveDate::from_ymd_opt(2026, 1, 6).unwrap()));
    }

    #[test]
    fn test_parse_date_with_prefix() {
        let result = parse_date("Mo. 06.01.26");
        assert_eq!(result, Some(NaiveDate::from_ymd_opt(2026, 1, 6).unwrap()));
    }

    #[test]
    fn test_parse_date_too_short() {
        assert_eq!(parse_date("1.1.26"), None);
    }

    #[test]
    fn test_parse_date_invalid() {
        assert_eq!(parse_date("Ort Name"), None);
    }

    #[test]
    fn test_parse_date_multibyte_no_panic() {
        // Byte-based slicing would split "ö"/"ß" mid-character and panic.
        assert_eq!(parse_date("Größenwahn"), None);
        assert_eq!(parse_date("Söchtenau"), None);
    }
}
