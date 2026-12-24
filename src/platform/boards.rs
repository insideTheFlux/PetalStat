//! What a motherboard calls the fan inputs of its Nuvoton monitoring chip. The chip only numbers them; Windows
//! (`windows/superio.rs`) and Linux (`linux/hwmon.rs`) both name them from here.

/// Names of the chip's first five fan inputs, in its own order (SYSFANIN, CPUFANIN, AUXFANIN0 to 2) on the board with
/// this product name. CPUFANIN is the CPU fan header on every board; boards known to wire more CPU fans get their own
/// names. Labels containing "CPU" are the ones the HUD shows.
pub(super) fn fan_labels(board: &str) -> [&'static str; 5] {
    BOARDS
        .iter()
        .find(|(name, _)| *name == board.trim())
        .map_or(DEFAULT_LABELS, |&(_, labels)| labels)
}

/// Input names on a board nobody has mapped yet.
const DEFAULT_LABELS: [&str; 5] = ["SYSFANIN", "CPU", "AUXFANIN0", "AUXFANIN1", "AUXFANIN2"];

/// Boards whose headers have been matched to the inputs by comparing live readings with HWiNFO's on that board.
/// ASUS SABERTOOTH X79 (2026-11-11): SYSFANIN 1137 / HWiNFO "Chassis1" 1131, CPUFANIN 2948 / "CPU" 2928, AUXFANIN0
/// 2195 / "CPU OPT" 2191, AUXFANIN1 4963 / "Assistant" 4963 rpm (the TUF assistant fan header). AUXFANIN2 is unconnected.
const BOARDS: [(&str, [&str; 5]); 1] = [(
    "SABERTOOTH X79",
    ["Chassis1", "CPU", "CPU OPT", "Assistant", "AUXFANIN2"],
)];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpufanin_is_the_cpu_fan_on_any_board() {
        assert_eq!(fan_labels("UNKNOWN BOARD")[1], "CPU");
        assert_eq!(fan_labels("")[1], "CPU");
    }

    #[test]
    fn the_sabertooth_x79_names_its_cpu_opt_header() {
        let names = fan_labels(" SABERTOOTH X79 ");
        assert_eq!(names[1], "CPU");
        assert_eq!(names[2], "CPU OPT");
        assert_eq!(names[0], "Chassis1");
        assert_eq!(names[3], "Assistant");
        assert_eq!(
            fan_labels("SABERTOOTH X79 R2.0")[2],
            "AUXFANIN0",
            "only the exact board"
        );
    }
}
