//! Where each character of a line sits, for platforms that ask a text field
//! for character bounds (AccessKit text runs).

use super::TextEditLayout;

impl TextEditLayout {
    /// The left edge and width of each character of line `line_index`, from
    /// the line's left edge. The characters are consecutive UTF-8 `lengths`
    /// from the line's start; any past the line's end (its newline) sit at the
    /// line's right edge with no width. A shaped cluster holding several
    /// characters (a ligature) is shared between them by byte length. Empty
    /// for a line the layout does not have.
    pub(crate) fn character_extents(&self, line_index: usize, lengths: &[u8]) -> Vec<(f32, f32)> {
        let Some(line) = self.lines.get(line_index) else {
            return Vec::new();
        };
        let mut clusters: Vec<_> = self
            .clusters
            .iter()
            .filter(|cluster| cluster.line_index == line_index)
            .collect();
        clusters.sort_by_key(|cluster| cluster.byte_start);
        let mut clusters = clusters.into_iter().peekable();
        let (line_start, line_end) = (line.range.start(), line.range.end());
        let mut extents = Vec::with_capacity(lengths.len());
        let mut start = line_start;
        let mut previous_end = 0.0;
        for length in lengths {
            let end = start + usize::from(*length);
            // Character starts advance, but overlapping clusters can end out of order.
            // Keep the first covering cluster until the character moves past it.
            while clusters
                .peek()
                .is_some_and(|cluster| cluster.byte_end <= start)
            {
                clusters.next();
            }
            let cluster = clusters
                .peek()
                .filter(|cluster| cluster.byte_start <= start);
            let extent = match cluster {
                _ if start >= line_end => (line.size.width, 0.0),
                Some(cluster) => {
                    let bytes = (cluster.byte_end - cluster.byte_start) as f32;
                    let from = (start - cluster.byte_start) as f32 / bytes;
                    let to = (end.min(cluster.byte_end) - cluster.byte_start) as f32 / bytes;
                    let left = cluster
                        .x_offset
                        .min(cluster.x_offset + cluster.advance_width);
                    let width = cluster.advance_width.abs();
                    // Laid out right to left, the cluster's first byte is on the right.
                    let offset = if cluster.rtl { 1.0 - to } else { from };
                    (left + width * offset, width * (to - from))
                }
                None => (previous_end, 0.0),
            };
            previous_end = extent.0 + extent.1;
            extents.push(extent);
            start = end;
        }
        extents
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_character_of_a_line_has_its_left_edge_and_width() {
        let layout = TextEditLayout::new("ab\ncd", 10.0, 20.0);
        assert_eq!(
            layout.character_extents(0, &[1, 1, 1]),
            [(0.0, 10.0), (10.0, 10.0), (20.0, 0.0)],
            "the newline sits at the line's end"
        );
        assert_eq!(
            layout.character_extents(1, &[1, 1]),
            [(0.0, 10.0), (10.0, 10.0)]
        );
        assert!(layout.character_extents(2, &[1]).is_empty());
    }

    #[test]
    fn multibyte_characters_follow_their_clusters() {
        let layout = TextEditLayout::new("中é", 12.0, 20.0);
        assert_eq!(
            layout.character_extents(0, &[3, 2]),
            [(0.0, 12.0), (12.0, 12.0)]
        );
    }

    #[test]
    fn rtl_characters_share_a_cluster_in_reverse_visual_order() {
        let mut layout = TextEditLayout::new("אבx", 10.0, 20.0);
        let mut pair = layout.clusters[0];
        pair.byte_end = "אב".len();
        pair.x_offset = 30.0;
        pair.advance_width = -20.0;
        pair.rtl = true;
        let mut last = layout.clusters[2];
        last.x_offset = 0.0;
        layout.clusters = vec![last, pair];

        assert_eq!(
            layout.character_extents(0, &[2, 2, 1]),
            [(20.0, 10.0), (10.0, 10.0), (0.0, 10.0)]
        );
    }

    #[test]
    fn first_covering_cluster_wins_and_gaps_keep_the_previous_edge() {
        let mut layout = TextEditLayout::new("abcdefg", 10.0, 20.0);
        let mut overlapping = layout.clusters[1];
        overlapping.byte_end = 5;
        overlapping.x_offset = 20.0;
        overlapping.advance_width = 40.0;
        // Two clusters start at b. A shorter cluster for c ends inside the longer one.
        layout.clusters = vec![
            layout.clusters[1],
            overlapping,
            layout.clusters[2],
            layout.clusters[6],
        ];

        assert_eq!(
            layout.character_extents(0, &[1; 7]),
            [
                (0.0, 0.0),
                (10.0, 10.0),
                (30.0, 10.0),
                (40.0, 10.0),
                (50.0, 10.0),
                (60.0, 0.0),
                (60.0, 10.0),
            ]
        );
    }
}
