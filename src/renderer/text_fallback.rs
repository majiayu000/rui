//! Splitting text into script runs and choosing a font for each run.
//!
//! Each grapheme cluster gets the Unicode script of its first character that has
//! one; HarfRust carries the script table and reports it through
//! [`Buffer::guess_segment_properties`]. Characters every script shares
//! (spaces, punctuation, digits) join the run before them, or the run after them
//! at the start of the text, so a run is only cut where the script changes.
//! Emoji are a run of their own. Each cluster takes the first font of its run's
//! fallback chain that has it: the requested font, then the fonts preferred for
//! the script, then every other loaded font; emoji try the emoji fonts first.
//! A cluster no font has stays in the requested font and shapes to `.notdef`,
//! which the plan reports as a missing glyph.

use crate::renderer::text_shaping::{ClusterDraft, TextScript, TextShapingFont};
use harfrust::{Buffer, Direction, Script};
use smallvec::{SmallVec, smallvec};
use std::ops::Range;

/// What a run is shaped as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunScript {
    /// A Unicode script and whether it is written right to left.
    Script {
        script: Script,
        rtl: bool,
    },
    Emoji,
    /// Only characters every script shares.
    Common,
}

impl RunScript {
    /// ISO 15924 code: the script's own, `Zsye` for emoji, `Zyyy` for common.
    pub(crate) fn tag(self) -> [u8; 4] {
        match self {
            Self::Script { script, .. } => script.tag().to_be_bytes(),
            Self::Emoji => *b"Zsye",
            Self::Common => *b"Zyyy",
        }
    }

    pub(crate) fn script(self) -> Option<Script> {
        match self {
            Self::Script { script, .. } => Some(script),
            Self::Emoji | Self::Common => None,
        }
    }

    pub(crate) fn is_rtl(self) -> bool {
        matches!(self, Self::Script { rtl: true, .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScriptRun {
    pub(crate) clusters: Range<usize>,
    pub(crate) script: RunScript,
}

fn cluster_script(buffer: &mut Buffer, cluster: &ClusterDraft, content: &str) -> RunScript {
    if cluster.script == TextScript::Emoji {
        return RunScript::Emoji;
    }
    let text = cluster.text(content);
    // ASCII letters are Latin and every other ASCII character is shared.
    if let &[byte] = text.as_bytes()
        && byte.is_ascii()
    {
        return if byte.is_ascii_alphabetic() {
            RunScript::Script {
                script: Script::LATIN,
                rtl: false,
            }
        } else {
            RunScript::Common
        };
    }
    buffer.clear();
    buffer.push_str(text);
    buffer.guess_segment_properties();
    match buffer.script() {
        None | Some(Script::COMMON | Script::INHERITED | Script::UNKNOWN) => RunScript::Common,
        Some(script) => RunScript::Script {
            script,
            rtl: buffer.direction() == Direction::RightToLeft,
        },
    }
}

/// Whether a shared character may join a run of `neighbour`. Digits stay out of
/// right-to-left runs: they read left to right and are shaped that way.
fn joins(cluster: &ClusterDraft, neighbour: RunScript) -> bool {
    match neighbour {
        RunScript::Script { rtl, .. } => !(rtl && cluster.script == TextScript::Number),
        RunScript::Emoji | RunScript::Common => false,
    }
}

/// Split `clusters` into maximal runs of one script.
pub(crate) fn script_runs(
    clusters: &[ClusterDraft],
    content: &str,
    buffer: &mut Buffer,
) -> SmallVec<[ScriptRun; 1]> {
    let mut scripts = clusters
        .iter()
        .map(|cluster| cluster_script(buffer, cluster, content));
    // In ASCII every shared character joins the one Latin run, or all
    // characters are shared. No need to store a script for every cluster.
    if !clusters.is_empty() && content.is_ascii() {
        let script = scripts
            .find(|&script| script != RunScript::Common)
            .unwrap_or(RunScript::Common);
        return smallvec![ScriptRun {
            clusters: 0..clusters.len(),
            script
        }];
    }
    let mut scripts: Vec<_> = scripts.collect();

    let mut previous = None;
    for (index, cluster) in clusters.iter().enumerate() {
        match scripts[index] {
            RunScript::Common => {
                if let Some(script) = previous.filter(|&script| joins(cluster, script)) {
                    scripts[index] = script;
                } else {
                    previous = None;
                }
            }
            RunScript::Emoji => previous = None,
            script => previous = Some(script),
        }
    }
    let mut next = None;
    for (index, cluster) in clusters.iter().enumerate().rev() {
        match scripts[index] {
            RunScript::Common => {
                if let Some(script) = next.filter(|&script| joins(cluster, script)) {
                    scripts[index] = script;
                } else {
                    next = None;
                }
            }
            RunScript::Emoji => next = None,
            script => next = Some(script),
        }
    }

    let mut runs = SmallVec::<[ScriptRun; 1]>::new();
    for (index, script) in scripts.into_iter().enumerate() {
        match runs.last_mut() {
            Some(run) if run.script == script => run.clusters.end = index + 1,
            _ => runs.push(ScriptRun {
                clusters: index..index + 1,
                script,
            }),
        }
    }
    runs
}

/// Families preferred for a script, best first, ahead of the other loaded fonts.
fn preferred_families(script: RunScript) -> &'static [&'static str] {
    const CJK: &[&str] = &[
        "Hiragino Sans GB",
        "STHeiti",
        "Noto Sans CJK",
        "Arial Unicode",
    ];
    match script {
        RunScript::Emoji => &["Apple Color Emoji", "Noto Color Emoji", "Apple Symbols"],
        RunScript::Common => &[],
        RunScript::Script { script, .. } => match &script.tag().to_be_bytes() {
            b"Hani" | b"Hira" | b"Kana" | b"Bopo" | b"Hang" => CJK,
            b"Arab" => &[
                "SF Arabic",
                "Geeza Pro",
                "Noto Sans Arabic",
                "Arial Unicode",
                "DejaVu Sans",
            ],
            b"Hebr" => &["SF Hebrew", "Arial", "Arial Unicode", "DejaVu Sans"],
            b"Deva" => &["Kohinoor Devanagari", "Noto Sans Devanagari"],
            b"Thai" => &["Thonburi", "Noto Sans Thai"],
            _ => &[],
        },
    }
}

/// Non-emoji runs have already tried the primary face. Emoji try it after
/// the preferred families unless it was itself one of their faces.
fn preferred_faces(
    fonts: &[TextShapingFont],
    primary_index: usize,
    script: RunScript,
    weight: u16,
) -> SmallVec<[usize; 8]> {
    let mut faces = SmallVec::<[usize; 8]>::new();
    for family in preferred_families(script) {
        let start = faces.len();
        faces.extend((0..fonts.len()).filter(|&index| {
            (script == RunScript::Emoji || index != primary_index)
                && fonts[index].family.eq_ignore_ascii_case(family)
        }));
        // Stable for equally close weights, keeping load order.
        faces[start..].sort_by_key(|&index| {
            let font = &fonts[index];
            (font.italic, font.weight.abs_diff(weight))
        });
    }
    if script == RunScript::Emoji && !faces.contains(&primary_index) {
        faces.push(primary_index);
    }
    faces
}

/// Only the primary and preferred faces have been tried. The remaining
/// indices are distinct and already in load order.
fn remaining_faces(font_count: usize, primary_index: usize, preferred: &[usize]) -> Vec<usize> {
    let mut rest = Vec::with_capacity(font_count - preferred.len());
    rest.extend((0..font_count).filter(|&i| i != primary_index && !preferred.contains(&i)));
    rest
}

/// Set the font of every cluster in `clusters`, one run of `script`: the first
/// font of the run's chain that has the cluster, except that whitespace stays in
/// the font before it when that font has it, so a fallback run is not cut at
/// every space.
pub(crate) fn assign_fonts(
    fonts: &[TextShapingFont],
    primary_index: usize,
    script: RunScript,
    weight: u16,
    content: &str,
    clusters: &mut [ClusterDraft],
) {
    let mut preferred = None;
    let mut remaining = None;
    let mut previous: Option<usize> = None;
    for cluster in clusters {
        let text = cluster.text(content);
        let supports = |font: usize| fonts[font].supports_cluster(text);
        let font = if let Some(font) =
            previous.filter(|&font| cluster.script == TextScript::Whitespace && supports(font))
        {
            font
        } else if script != RunScript::Emoji && supports(primary_index) {
            primary_index
        } else {
            let faces = preferred
                .get_or_insert_with(|| preferred_faces(fonts, primary_index, script, weight));
            let find = |indices: &[usize]| indices.iter().copied().find(|&font| supports(font));
            find(faces)
                .or_else(|| {
                    // Build the tail once, only if the preferred faces miss.
                    let rest = remaining
                        .get_or_insert_with(|| remaining_faces(fonts.len(), primary_index, faces));
                    find(rest)
                })
                .unwrap_or(primary_index)
        };
        cluster.font_index = font;
        previous = Some(font);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::text::TextRequest;
    use crate::renderer::text_shaping::build_cluster_drafts;

    fn runs(content: &str) -> Vec<(String, String)> {
        let request = TextRequest::new(content, 14.0, 400, None, 1.2);
        let mut clusters = Vec::new();
        build_cluster_drafts(0, request, &mut clusters);
        script_runs(&clusters, content, &mut Buffer::new())
            .into_iter()
            .map(|run| {
                let start = clusters[run.clusters.start].byte_start;
                let end = clusters[run.clusters.end - 1].byte_end;
                (
                    String::from_utf8_lossy(&run.script.tag()).into_owned(),
                    content[start..end].to_string(),
                )
            })
            .collect()
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected
            .iter()
            .map(|(tag, text)| (tag.to_string(), text.to_string()))
            .collect()
    }

    #[test]
    fn preferred_faces_keep_weight_and_load_order_without_retrying_the_primary() {
        use crate::renderer::text_shaping::FontBytes;
        use std::sync::Arc;

        let bytes = include_bytes!("../../tests/fonts/JetBrainsMono-subset.ttf");
        let fixture = TextShapingFont::new("Other", 0, Arc::new(FontBytes::Static(bytes)))
            .expect("fixture face");
        let face = |family: &str, weight, italic| {
            let mut font = fixture.clone();
            font.family = family.into();
            font.weight = weight;
            font.italic = italic;
            font
        };
        let fonts = [
            face("STHeiti", 500, false),
            face("Hiragino Sans GB", 500, true),
            face("hiragino sans gb", 400, false),
            face("Hiragino Sans GB", 600, false),
            face("Apple Symbols", 400, false),
            face("Apple Color Emoji", 400, false),
        ];
        let han = RunScript::Script {
            script: Script::HAN,
            rtl: false,
        };
        let preferred = preferred_faces(&fonts, 0, han, 500);
        assert_eq!(&preferred[..], &[2, 3, 1]);
        assert_eq!(remaining_faces(fonts.len(), 0, &preferred), [4, 5]);
        assert_eq!(&preferred_faces(&fonts, 0, han, 600)[..], &[3, 2, 1]);
        assert_eq!(&preferred_faces(&fonts, 2, han, 600)[..], &[3, 1, 0]);
        assert_eq!(
            &preferred_faces(&fonts, 0, RunScript::Emoji, 400)[..],
            &[5, 4, 0]
        );
        let emoji = preferred_faces(&fonts, 5, RunScript::Emoji, 400);
        assert_eq!(&emoji[..], &[5, 4]);
        assert_eq!(remaining_faces(fonts.len(), 5, &emoji), [0, 1, 2, 3]);
    }

    #[test]
    fn runs_change_only_where_the_script_does() {
        assert_eq!(
            runs("Hello, 世界! مرحبا بالعالم 123 👋🏽 ok"),
            pairs(&[
                ("Latn", "Hello, "),
                ("Hani", "世界! "),
                ("Arab", "مرحبا بالعالم "),
                ("Zyyy", "123 "),
                ("Zsye", "👋🏽"),
                ("Latn", " ok"),
            ])
        );
    }

    #[test]
    fn leading_shared_characters_join_the_run_after_them() {
        assert_eq!(runs("  (hi)"), pairs(&[("Latn", "  (hi)")]));
        assert_eq!(runs("12 ab"), pairs(&[("Latn", "12 ab")]));
        assert_eq!(runs("..."), pairs(&[("Zyyy", "...")]));
        assert_eq!(runs("42 [:] _ ~"), pairs(&[("Zyyy", "42 [:] _ ~")]));
        assert!(runs("\r\n\t").is_empty());
    }

    #[test]
    fn combining_marks_and_kana_stay_in_their_runs() {
        assert_eq!(runs("cafe\u{301}"), pairs(&[("Latn", "cafe\u{301}")]));
        assert_eq!(
            runs("カタカナ ひらがな"),
            pairs(&[("Kana", "カタカナ "), ("Hira", "ひらがな")])
        );
    }

    #[test]
    fn digits_do_not_join_right_to_left_runs() {
        assert_eq!(
            runs("שלום 42 עולם"),
            pairs(&[("Hebr", "שלום "), ("Zyyy", "42"), ("Hebr", " עולם")])
        );
    }
}
