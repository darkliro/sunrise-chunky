//! Small formatting helpers shared by command replies and progress messages.

/// `50.00%`, two decimals, matching Chunky's progress output.
pub fn percent(percent: f64) -> String {
    format!("{percent:.2}%")
}

/// A whole number of seconds as `1h 2m 3s`, dropping empty leading units.
pub fn duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let seconds = seconds % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m {seconds}s")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

/// Chunks per second with one decimal, the unit Chunky prints.
pub fn rate(chunks_per_second: f64) -> String {
    format!("{chunks_per_second:.1} chunks/s")
}

/// A whole number without its fractional part (`500`, not `500.0`).
pub fn number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 9.0e15 {
        format!("{value:.0}")
    } else {
        format!("{value}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_has_two_decimals() {
        assert_eq!(percent(0.0), "0.00%");
        assert_eq!(percent(12.3456), "12.35%");
        assert_eq!(percent(100.0), "100.00%");
    }

    #[test]
    fn duration_drops_empty_leading_units() {
        assert_eq!(duration(0), "0s");
        assert_eq!(duration(59), "59s");
        assert_eq!(duration(60), "1m 0s");
        assert_eq!(duration(3_661), "1h 1m 1s");
    }

    #[test]
    fn rate_has_one_decimal() {
        assert_eq!(rate(0.0), "0.0 chunks/s");
        assert_eq!(rate(123.456), "123.5 chunks/s");
    }

    #[test]
    fn number_drops_the_fraction_for_whole_values() {
        assert_eq!(number(500.0), "500");
        assert_eq!(number(-32.0), "-32");
        assert_eq!(number(12.5), "12.5");
    }
}
