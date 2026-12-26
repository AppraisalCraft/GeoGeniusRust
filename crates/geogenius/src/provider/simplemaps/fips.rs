//! The state that a county's FIPS code is assigned within.
//!
//! A county FIPS code is the two digits of its state and three of its own. The `state_id` of a
//! row describes the row's address instead, and the two differ wherever mail crosses a state
//! line. Neither file says which digits belong to which state, so the table is here.
//!
//! The Freely Associated States (`FM`, `MH`, `PW`) had codes in a standard that is withdrawn.
//! They have no US counties, so they are left out.

/// Sorted. The 50 states, the District of Columbia, and the five inhabited territories.
const STATES: [(&str, &str); 56] = [
    ("01", "AL"),
    ("02", "AK"),
    ("04", "AZ"),
    ("05", "AR"),
    ("06", "CA"),
    ("08", "CO"),
    ("09", "CT"),
    ("10", "DE"),
    ("11", "DC"),
    ("12", "FL"),
    ("13", "GA"),
    ("15", "HI"),
    ("16", "ID"),
    ("17", "IL"),
    ("18", "IN"),
    ("19", "IA"),
    ("20", "KS"),
    ("21", "KY"),
    ("22", "LA"),
    ("23", "ME"),
    ("24", "MD"),
    ("25", "MA"),
    ("26", "MI"),
    ("27", "MN"),
    ("28", "MS"),
    ("29", "MO"),
    ("30", "MT"),
    ("31", "NE"),
    ("32", "NV"),
    ("33", "NH"),
    ("34", "NJ"),
    ("35", "NM"),
    ("36", "NY"),
    ("37", "NC"),
    ("38", "ND"),
    ("39", "OH"),
    ("40", "OK"),
    ("41", "OR"),
    ("42", "PA"),
    ("44", "RI"),
    ("45", "SC"),
    ("46", "SD"),
    ("47", "TN"),
    ("48", "TX"),
    ("49", "UT"),
    ("50", "VT"),
    ("51", "VA"),
    ("53", "WA"),
    ("54", "WV"),
    ("55", "WI"),
    ("56", "WY"),
    ("60", "AS"),
    ("66", "GU"),
    ("69", "MP"),
    ("72", "PR"),
    ("78", "VI"),
];

/// The postal code of the state with this two-digit FIPS code.
pub fn state_for_prefix(prefix: &str) -> Option<&'static str> {
    let found = STATES.binary_search_by_key(&prefix, |(fips, _)| fips);
    found.ok().map(|index| STATES[index].1)
}

/// The state of a five-digit county code.
pub(super) fn state_of_county(fips: &str) -> Option<&'static str> {
    if fips.len() != 5 {
        return None;
    }
    state_for_prefix(fips.get(..2)?)
}

/// Whether the USPS defines this state code and the Census does not.
pub(super) fn is_usps_only(state: &str) -> bool {
    matches!(state, "AA" | "AE" | "AP" | "FM" | "MH" | "PW")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_county_is_in_the_state_of_its_first_two_digits() {
        for (county, state) in [
            ("51107", "VA"),
            ("11001", "DC"),
            ("06037", "CA"),
            ("02016", "AK"),
            ("09001", "CT"),
            ("72097", "PR"),
            ("78010", "VI"),
            ("66010", "GU"),
            ("60010", "AS"),
            ("69110", "MP"),
        ] {
            assert_eq!(state_of_county(county), Some(state), "{county}");
        }
    }

    #[test]
    fn other_codes_name_no_state() {
        let unassigned = [
            "00", "03", "07", "14", "43", "52", "64", "68", "70", "74", "99", "ab",
        ];
        for prefix in unassigned {
            assert_eq!(state_of_county(&format!("{prefix}001")), None, "{prefix}");
        }
        for code in ["", "51", "511", "511070", "5é07"] {
            assert_eq!(state_of_county(code), None, "{code}");
        }
    }

    #[test]
    fn the_table_is_sorted_and_has_no_usps_only_code() {
        assert!(STATES.is_sorted_by(|a, b| a.0 < b.0));
        assert!(!STATES.iter().any(|(_, state)| is_usps_only(state)));
    }
}
