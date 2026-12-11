use chrono::Datelike;

use blaue_tonne_rust::errors::PlanError;
use blaue_tonne_rust::pdf_parser::{DistrictKey, index_districts, index_zones};

mod common;
use common::{blank_pdf_bytes, key, plan_fixture_bytes, stadt_fixture_bytes};

/// Every committed plan; each runs through the same assertions.
const FIXTURE_YEARS: [u16; 2] = [2026, 2027];

// --- Every known district appears in the index with at least one date ---
//
// The macro generates one #[test] per district and the DISTRICTS constant, so
// the district list exists exactly once.

macro_rules! district_tests {
    ($(($name:ident, $district:expr)),* $(,)?) => {
        const DISTRICTS: &[&str] = &[$($district),*];

        $(
            #[test]
            fn $name() {
                for year in FIXTURE_YEARS {
                    let index = index_districts(&plan_fixture_bytes(year))
                        .unwrap_or_else(|e| panic!("{} fixture failed to index: {:?}", year, e));
                    let district = index
                        .get(&key($district))
                        .unwrap_or_else(|| {
                            panic!("district '{}' is not in the {} index", $district, year)
                        });
                    assert!(
                        !district.dates.is_empty(),
                        "no dates indexed for district '{}' in {}",
                        $district,
                        year
                    );
                }
            }
        )*
    };
}

district_tests! {
    (test_district_albaching, "Albaching"),
    (test_district_amerang, "Amerang"),
    (test_district_aschau, "Aschau"),
    (test_district_babensham, "Babensham"),
    (test_district_bad_aibling, "Bad Aibling"),
    (test_district_bad_endorf, "Bad Endorf"),
    (test_district_bad_feilnbach, "Bad Feilnbach"),
    (test_district_bernau, "Bernau"),
    (test_district_brannenburg, "Brannenburg"),
    (test_district_breitbrunn, "Breitbrunn"),
    (test_district_bruckmuhl_1, "Bruckmühl 1"),
    (test_district_bruckmuhl_2, "Bruckmühl 2"),
    (test_district_edling, "Edling"),
    (test_district_eggstatt, "Eggstätt"),
    (test_district_eiselfing, "Eiselfing"),
    (test_district_feldkirchen_1, "Feldkirchen 1"),
    (test_district_feldkirchen_2, "Feldkirchen 2"),
    (test_district_flintsbach, "Flintsbach"),
    (test_district_frasdorf, "Frasdorf"),
    (test_district_griesstatt, "Griesstätt"),
    (test_district_grosskarolinenfeld_1, "Großkarolinenfeld 1"),
    (test_district_grosskarolinenfeld_2, "Großkarolinenfeld 2"),
    (test_district_gstadt, "Gstadt"),
    (test_district_halfing, "Halfing"),
    (test_district_hoslwang, "Höslwang"),
    (test_district_kiefersfelden, "Kiefersfelden"),
    (test_district_kolbermoor, "Kolbermoor"),
    (test_district_neubeuern, "Neubeuern"),
    (test_district_nussdorf, "Nußdorf am Inn"),
    (test_district_oberaudorf, "Oberaudorf"),
    (test_district_pfaffing, "Pfaffing"),
    (test_district_prien, "Prien a. Chiemsee"),
    (test_district_prutting, "Prutting"),
    (test_district_ramerberg, "Ramerberg"),
    (test_district_raubling_1, "Raubling 1"),
    (test_district_raubling_2, "Raubling 2"),
    (test_district_raubling_3, "Raubling 3"),
    (test_district_riedering, "Riedering"),
    (test_district_rimsting, "Rimsting"),
    (test_district_rohrdorf, "Rohrdorf"),
    (test_district_rott, "Rott am Inn"),
    (test_district_samerberg, "Samerberg"),
    (test_district_schechen, "Schechen"),
    (test_district_schonstett, "Schonstett"),
    (test_district_soyen, "Soyen"),
    (test_district_stephanskirchen_1, "Stephanskirchen 1"),
    (test_district_stephanskirchen_2, "Stephanskirchen 2"),
    (test_district_soechtenau, "Söchtenau"),
    (test_district_tuntenhausen, "Tuntenhausen"),
    (test_district_vogtareuth, "Vogtareuth"),
}

// --- Error paths ---

#[test]
fn test_unknown_district_is_absent_from_the_index() {
    for year in FIXTURE_YEARS {
        let index = index_districts(&plan_fixture_bytes(year)).expect("fixture must index");
        assert!(!index.contains_key(&key("NonexistentDistrict")), "{year}");
    }
}

#[test]
fn test_invalid_bytes_rejected() {
    // `index_districts` can only ever produce `PlanError::Failed`, so matching
    // the variant would assert nothing — the message carries the reason.
    let result = index_districts(b"not a pdf");
    assert!(
        matches!(result, Err(PlanError::Failed(ref d)) if d.contains("cross-reference")),
        "expected a parse failure for invalid bytes, got: {result:?}"
    );
}

#[test]
fn test_every_page_of_the_document_is_read() {
    // Each fixture's districts are split across its two pages, so an index that
    // stopped after the first would be missing the second page's names.
    for year in FIXTURE_YEARS {
        let index = index_districts(&plan_fixture_bytes(year)).expect("fixture must index");
        assert!(index.contains_key(&key("Albaching")), "{year}: page 1");
        assert!(index.contains_key(&key("Vogtareuth")), "{year}: page 2");
    }
}

#[test]
fn test_all_districts_count() {
    assert_eq!(DISTRICTS.len(), 50);
}

#[test]
fn test_the_index_holds_the_districts_and_nothing_else() {
    // The per-district tests only assert that a name is present. Without this
    // one, rows next to the table — the "Altpapiertonne" heading above the
    // first district, the address line below the last — index as districts and
    // the startup log reports more of them than the plan has.
    let mut expected: Vec<DistrictKey> = DISTRICTS.iter().map(|d| key(d)).collect();
    expected.sort();

    for year in FIXTURE_YEARS {
        let index = index_districts(&plan_fixture_bytes(year)).expect("fixture must index");
        let mut indexed: Vec<&DistrictKey> = index.keys().collect();
        indexed.sort();
        assert_eq!(indexed, expected.iter().collect::<Vec<_>>(), "{year}");
    }
}

#[test]
fn test_every_district_has_a_years_worth_of_ascending_dates() {
    // A date row paired with the wrong name row — swapped before/after, or a
    // neighbouring district's — shows up as a wrong count, a foreign year or an
    // out-of-order date.
    for year in FIXTURE_YEARS {
        let index = index_districts(&plan_fixture_bytes(year)).expect("fixture must index");
        for district in index.values() {
            let dates = &district.dates;
            assert!(
                (13..=14).contains(&dates.len()),
                "{year} {}: {} dates",
                district.name,
                dates.len()
            );
            assert!(
                dates.iter().all(|d| d.year() == i32::from(year)),
                "{year} {}: {dates:?}",
                district.name
            );
            assert!(
                dates.windows(2).all(|w| w[0] < w[1]),
                "{year} {}: not ascending: {dates:?}",
                district.name
            );
        }
    }
}

#[test]
fn test_the_2027_plan_is_indexed_as_printed() {
    let index = index_districts(&plan_fixture_bytes(2027)).expect("fixture must index");

    let cases: [(&str, &[&str]); 4] = [
        // First entry, page 1.
        (
            "Albaching",
            &[
                "2027-01-05",
                "2027-02-02",
                "2027-03-02",
                "2027-03-31",
                "2027-04-27",
                "2027-05-25",
                "2027-06-22",
                "2027-07-20",
                "2027-08-17",
                "2027-09-14",
                "2027-10-12",
                "2027-11-09",
                "2027-12-07",
            ],
        ),
        // Fourteen dates; printed with a trailing space.
        (
            "Aschau",
            &[
                "2027-01-02",
                "2027-01-29",
                "2027-02-26",
                "2027-03-25",
                "2027-04-23",
                "2027-05-22",
                "2027-06-18",
                "2027-07-16",
                "2027-08-13",
                "2027-09-10",
                "2027-10-08",
                "2027-11-06",
                "2027-12-03",
                "2027-12-31",
            ],
        ),
        // Name split across two spans.
        (
            "Großkarolinenfeld 1",
            &[
                "2027-01-19",
                "2027-02-16",
                "2027-03-16",
                "2027-04-13",
                "2027-05-11",
                "2027-06-08",
                "2027-07-06",
                "2027-08-03",
                "2027-08-31",
                "2027-09-28",
                "2027-10-26",
                "2027-11-23",
                "2027-12-21",
            ],
        ),
        // Last entry, page 2.
        (
            "Vogtareuth",
            &[
                "2027-01-07",
                "2027-02-03",
                "2027-03-03",
                "2027-04-01",
                "2027-04-28",
                "2027-05-26",
                "2027-06-23",
                "2027-07-21",
                "2027-08-18",
                "2027-09-15",
                "2027-10-13",
                "2027-11-10",
                "2027-12-08",
            ],
        ),
    ];

    for (name, expected) in cases {
        let district = index
            .get(&key(name))
            .unwrap_or_else(|| panic!("district '{name}' is not in the 2027 index"));
        assert_eq!(district.name, name);
        let dates: Vec<String> = district
            .dates
            .iter()
            .map(|d| d.format("%Y-%m-%d").to_string())
            .collect();
        assert_eq!(dates, expected, "{name}");
    }

    // The plan prints 652 `dd.mm.yy` cells; a dropped or doubled row changes the sum.
    let total: usize = index.values().map(|d| d.dates.len()).sum();
    assert_eq!(total, 652);
}

// --- DistrictKey, the rule the index is keyed on ---

#[test]
fn test_district_key_ignores_whitespace_and_case() {
    for spelling in [
        "Bad Aibling",
        "BadAibling",
        "B a d  Aibling",
        "  Bad Aibling ",
        "bad aibling",
        "BAD AIBLING",
    ] {
        assert_eq!(key(spelling).as_str(), "badaibling");
    }
}

#[test]
fn test_district_key_is_idempotent() {
    // `DistrictIndex::from_pairs` re-keys printed names, and a key's own text
    // has to key to itself.
    for district in DISTRICTS {
        let once = key(district);
        assert_eq!(key(once.as_str()), once, "district {district:?}");
    }
}

// A readable PDF without a district table is not an error: it contributes
// nothing. `test_a_plan_without_districts_refuses_to_start` in `test_index.rs`
// depends on both halves of that — this test names the cause if `blank_pdf_bytes`
// ever stops parsing.
#[test]
fn test_a_pdf_without_a_district_table_indexes_nothing() {
    let index = index_districts(&blank_pdf_bytes()).expect("a blank PDF must still parse");
    assert!(index.is_empty(), "expected no districts, got: {index:?}");
}

// --- Stadt Rosenheim: zones are table columns ---

#[test]
fn test_every_zone_of_the_stadt_plan_is_indexed() {
    let expected: std::collections::HashSet<DistrictKey> = ["1", "2", "3", "4", "5", "6"]
        .into_iter()
        .map(key)
        .collect();
    for year in FIXTURE_YEARS {
        let index = index_zones(&stadt_fixture_bytes(year))
            .unwrap_or_else(|e| panic!("{year} Stadt fixture failed to index: {e:?}"));
        let keys: std::collections::HashSet<DistrictKey> = index.keys().cloned().collect();
        assert_eq!(keys, expected, "{year}");
        for (zone, entry) in &index {
            assert_eq!(entry.dates.len(), 13, "{year} zone {zone:?}");
        }
    }
}

#[test]
fn test_zone_dates_are_read_column_by_column() {
    let dates_of = |year, zone| -> Vec<String> {
        index_zones(&stadt_fixture_bytes(year))
            .expect("Stadt fixture must parse")
            .remove(&key(zone))
            .unwrap_or_else(|| panic!("zone {zone} missing in {year}"))
            .dates
            .iter()
            .map(|d| d.format("%d.%m.%y").to_string())
            .collect()
    };

    assert_eq!(
        dates_of(2026, "1"),
        [
            "09.01.26", "06.02.26", "06.03.26", "02.04.26", "30.04.26", "29.05.26", "26.06.26",
            "24.07.26", "21.08.26", "18.09.26", "16.10.26", "13.11.26", "11.12.26",
        ]
    );
    // 08.05.27 is a Saturday: a holiday shift, still in zone 6's column.
    assert_eq!(
        dates_of(2027, "6"),
        [
            "15.01.27", "12.02.27", "12.03.27", "09.04.27", "08.05.27", "04.06.27", "02.07.27",
            "30.07.27", "27.08.27", "24.09.27", "22.10.27", "19.11.27", "17.12.27",
        ]
    );
}

// With the empty-index guard, a plan URL filed under the wrong area fails startup.
#[test]
fn test_each_parser_finds_nothing_in_the_other_areas_plan() {
    let zones = index_zones(&plan_fixture_bytes(2026)).expect("LK fixture must parse");
    assert!(zones.is_empty(), "zones in the LK plan: {zones:?}");
    let districts = index_districts(&stadt_fixture_bytes(2026)).expect("Stadt fixture must parse");
    assert!(
        districts.is_empty(),
        "districts in the Stadt plan: {districts:?}"
    );
}
