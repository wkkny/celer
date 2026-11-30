//! Emoji offered in the reaction picker, grouped like a phone keyboard.
//! Backed by the `emojis` crate (Unicode CLDR order and groups).

use std::sync::OnceLock;

pub const DEFAULT_QUICK: [&str; 6] = ["👍", "❤️", "😂", "😮", "😢", "🙏"];

/// Most emoji the quick bar can hold.
pub const MAX_QUICK: usize = 8;

type Category = (&'static str, Vec<&'static str>);

/// Unicode emoji groups for the picker, built once.
pub fn categories() -> &'static [Category] {
    static CATEGORIES: OnceLock<Vec<Category>> = OnceLock::new();
    CATEGORIES.get_or_init(|| {
        emojis::Group::iter()
            .map(|group| {
                let name = match group {
                    emojis::Group::SmileysAndEmotion => "Smileys & emotion",
                    emojis::Group::PeopleAndBody => "People & body",
                    emojis::Group::AnimalsAndNature => "Animals & nature",
                    emojis::Group::FoodAndDrink => "Food & drink",
                    emojis::Group::TravelAndPlaces => "Travel & places",
                    emojis::Group::Activities => "Activities",
                    emojis::Group::Objects => "Objects",
                    emojis::Group::Symbols => "Symbols",
                    emojis::Group::Flags => "Flags",
                };
                let glyphs = group.emojis().map(|e| e.as_str()).collect();
                (name, glyphs)
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_quick_and_max() {
        assert_eq!(DEFAULT_QUICK.len(), 6);
        assert!(DEFAULT_QUICK.contains(&"👍"));
        assert_eq!(MAX_QUICK, 8);
        assert!(MAX_QUICK >= DEFAULT_QUICK.len());
    }

    #[test]
    fn categories_are_nonempty() {
        let cats = categories();
        assert!(!cats.is_empty());
        assert!(cats.iter().any(|(name, glyphs)| *name == "Smileys & emotion" && !glyphs.is_empty()));
    }
}
