use crate::ui;

#[derive(Debug, Default, PartialEq)]
struct NetworkStats {
    total_nodes: usize,
    files_with_all_nodes: usize,
    average_coverage: f64,
    total_propagation: f64,
}

fn stats(nodes: usize, coverage: impl Iterator<Item = usize>) -> NetworkStats {
    if nodes == 0 {
        return NetworkStats::default();
    }
    let (mut files, mut total, mut complete) = (0, 0, 0);
    for count in coverage {
        files += 1;
        total += count;
        complete += usize::from(count == nodes);
    }
    if files == 0 {
        return NetworkStats::default();
    }
    let average = total as f64 / files as f64;
    NetworkStats {
        total_nodes: nodes,
        files_with_all_nodes: complete,
        average_coverage: average,
        total_propagation: average / nodes as f64 * 100.0,
    }
}

/// Format a propagation indicator from the number of sources for each visible file.
/// Strong relay coverage needs at least five relays. Three servers suffice for blobs.
pub fn propagation(is_server: bool, nodes: usize, coverage: impl Iterator<Item = usize>) -> String {
    let stats = stats(nodes, coverage);
    let (symbol, label) = match stats.total_nodes {
        0 => (ui::red("✗"), "Broken"),
        1 => (ui::yellow("⚠"), "Fragile"),
        2 => (ui::yellow("◐"), "Weak"),
        _ if stats.total_propagation >= 100.0 => (ui::green("●"), "Nominal"),
        _ if (is_server || nodes >= 5) && stats.total_propagation > 95.0 => {
            (ui::green("◕"), "Strong")
        }
        _ => (ui::cyan("◑"), "Average"),
    };
    format!("{symbol} {label}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_preserves_network_counts_and_averages() {
        assert_eq!(stats(0, [0].into_iter()), NetworkStats::default());
        assert_eq!(stats(3, std::iter::empty()), NetworkStats::default());
        assert_eq!(
            stats(3, [3, 1].into_iter()),
            NetworkStats {
                total_nodes: 3,
                files_with_all_nodes: 1,
                average_coverage: 2.,
                total_propagation: 2. / 3. * 100.,
            }
        );
        assert_eq!(stats(3, [3, 3, 1].into_iter()).files_with_all_nodes, 2);
    }

    #[test]
    fn strength_thresholds_match_browse_for_both_networks() {
        for server in [false, true] {
            for (nodes, counts, expected) in [
                (0, vec![0], "✗ Broken"),
                (3, vec![], "✗ Broken"),
                (1, vec![1], "⚠ Fragile"),
                (2, vec![2], "◐ Weak"),
                (3, vec![3; 3], "● Nominal"),
                (3, vec![1, 1, 2], "◑ Average"),
                (4, vec![2, 1, 3, 2], "◑ Average"),
                (5, vec![3; 10], "◑ Average"),
                (5, vec![5, 5, 5, 4], "◑ Average"),
                (5, vec![5, 5, 5, 5, 4], "◕ Strong"),
            ] {
                assert_eq!(
                    ui::strip_ansi(&propagation(server, nodes, counts.into_iter())),
                    expected
                );
            }
        }
        let almost_full = std::iter::repeat_n(3, 19).chain([2]);
        assert_eq!(
            propagation(true, 3, almost_full.clone()),
            format!("{} Strong", ui::green("◕"))
        );
        assert_eq!(
            propagation(false, 3, almost_full),
            format!("{} Average", ui::cyan("◑"))
        );
    }
}
