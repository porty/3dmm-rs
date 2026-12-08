//! `--edition` and `--voices`: which edition of the CD supplies the sounds and the 3-D
//! fonts when both are there (`mm_content::edition`).

use mm_content::{Edition, EditionChoice, EditionUse};

/// The command-line choice of edition, over `$MM_EDITION` / `$MM_VOICES` and the settings
/// file's `edition` / `voices`.
#[derive(clap::Args, Clone, Copy, Debug, Default)]
pub struct EditionArgs {
    /// Which edition of the 3D Movie Maker CD supplies the sounds and the 3-D fonts, the
    /// files the US and UK discs differ in: us or uk. Needs that edition's content: a
    /// second --content (the other disc or its folder), or content.us / content.uk in the
    /// settings file. Default: the settings file's `edition`, else the content found
    #[arg(long, global = true, value_name = "EDITION", value_parser = parse_edition)]
    pub edition: Option<Edition>,
    /// The edition for the sounds alone (speech and sound names), over --edition: for
    /// example `--edition us --voices uk` for British voices with everything else US
    #[arg(long, global = true, value_name = "EDITION", value_parser = parse_edition)]
    pub voices: Option<Edition>,
}

fn parse_edition(s: &str) -> Result<Edition, String> {
    s.parse()
}

impl EditionArgs {
    /// As an [`EditionChoice`].
    pub fn choice(&self) -> EditionChoice {
        EditionChoice {
            edition: self.edition,
            voices: self.voices,
        }
    }
}

/// Tell (on stderr, prefixed by `app`) what was asked for and isn't there, and edition
/// values in the environment or the settings file that were ignored.
pub fn report(app: &str, used: &EditionUse) {
    for n in &used.notes {
        if n.ends_with("isn't here") {
            eprintln!(
                "{app}: {n}; add it with a second --content, or content.us / content.uk in the settings file"
            );
        } else {
            eprintln!("{app}: {n}");
        }
    }
}
