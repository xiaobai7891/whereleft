//! Searches that the user has given a name, and what was searched for before.

use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::config::or_default;
use crate::query::find::Column;
use crate::query::rank::Kind;

/// So much of the past is remembered.
const MOST: usize = 50;

/// Where to search.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Place {
    #[default]
    Everywhere,
    Drive(char),
    /// The recent folders.
    Projects,
    Folder(PathBuf),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Search {
    pub name: String,
    pub text: String,
    pub kind: Kind,
    pub place: Place,
    /// The column and whether the largest comes first.
    pub sort: Option<(Column, bool)>,
}

impl Search {
    /// Whether it finds the same, whatever it is called.
    pub fn is_like(&self, other: &Self) -> bool {
        self.text.trim() == other.text.trim()
            && (self.kind, &self.place, self.sort) == (other.kind, &other.place, other.sort)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Searches {
    #[serde(deserialize_with = "readable")]
    pub saved: Vec<Search>,
    /// What was typed, the last one first.
    #[serde(deserialize_with = "or_default")]
    history: Vec<String>,
    keeps_history: bool,
}

impl Default for Searches {
    fn default() -> Self {
        Self { saved: vec![], history: vec![], keeps_history: true }
    }
}

/// One that this version cannot read must not cost the user the others.
fn readable<'de, D: Deserializer<'de>>(input: D) -> Result<Vec<Search>, D::Error> {
    let Value::Array(saved) = Value::deserialize(input)? else { return Ok(vec![]) };
    Ok(saved.into_iter().filter_map(|search| serde_json::from_value(search).ok()).collect())
}

impl Searches {
    pub fn history(&self) -> &[String] {
        &self.history
    }

    pub fn keeps_history(&self) -> bool {
        self.keeps_history
    }

    /// Nothing is kept of the past once the user does not want that any more.
    pub fn keep_history(&mut self, is_wanted: bool) {
        self.keeps_history = is_wanted;
        self.forget();
    }

    pub fn forget(&mut self) {
        self.history.clear();
    }

    /// Something was found with this text. Returns whether anything has changed.
    pub fn remember(&mut self, text: &str) -> bool {
        let text = text.trim();
        if !self.keeps_history || text.is_empty() || self.history.first().is_some_and(|last| last == text) {
            return false;
        }
        self.history.retain(|other| other != text);
        self.history.insert(0, text.into());
        self.history.truncate(MOST);
        true
    }

    /// Takes the place of another one with this name.
    pub fn save(&mut self, search: Search) {
        match self.saved.iter_mut().find(|other| other.name == search.name) {
            Some(other) => *other = search,
            None => self.saved.push(search),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn search(name: &str, text: &str) -> Search {
        Search { name: name.into(), text: text.into(), ..Search::default() }
    }

    #[test]
    fn the_last_ones_come_first_and_none_comes_twice() {
        let mut searches = Searches::default();
        assert!(searches.remember("a") && searches.remember(" b ") && searches.remember("a"));
        assert!(!searches.remember("a") && !searches.remember("  "));
        assert_eq!(searches.history(), ["a", "b"]);
        for i in 0..100 {
            searches.remember(&i.to_string());
        }
        assert_eq!((searches.history().len(), searches.history()[0].as_str()), (MOST, "99"));
        searches.keep_history(false);
        assert!(!searches.remember("secret") && searches.history().is_empty());
        searches.keep_history(true);
        assert!(searches.remember("a"));
    }

    #[test]
    fn a_name_belongs_to_one_search() {
        let mut searches = Searches::default();
        searches.save(search("大文件", "size:>1gb"));
        searches.save(search("图片", "pic:"));
        searches.save(search("大文件", "size:>2gb"));
        assert_eq!(searches.saved, [search("大文件", "size:>2gb"), search("图片", "pic:")]);
        assert!(search("a", "x ").is_like(&search("b", "x")));
        assert!(!search("a", "x").is_like(&Search { kind: Kind::Audio, ..search("a", "x") }));
    }

    #[test]
    fn they_survive_saving_and_what_cannot_be_read_costs_none_of_the_others() {
        let mut searches = Searches::default();
        let place = Place::Folder(r"E:\订单".into());
        searches
            .save(Search { place, sort: Some((Column::Size, true)), ..search("订单", "\"a b\" *.pdf") });
        searches.remember("size:>1mb");
        let text = serde_json::to_string(&searches).unwrap();
        assert_eq!(serde_json::from_str::<Searches>(&text).unwrap(), searches);
        let text = r#"{"saved":[{"name":"a","kind":"Smell"},7,{"name":"b","text":"x"}],"history":3}"#;
        let read: Searches = serde_json::from_str(text).unwrap();
        assert_eq!(read, Searches { saved: vec![search("b", "x")], ..Searches::default() });
        assert_eq!(serde_json::from_str::<Searches>(r#"{"saved":{}}"#).unwrap(), Searches::default());
    }
}
