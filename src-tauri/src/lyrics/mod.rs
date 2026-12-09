pub mod lrc;
pub mod finder;
pub use lrc::{LyricLine, Lyrics};
pub use finder::{find_lrc_for, load_lyrics};
