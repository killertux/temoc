//! Finds the pages of a run before any of them runs, and splits them into
//! shards.

use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeSet;
use std::fmt::{self, Display};
use std::fs::{metadata, read_dir};
use std::num::ParseIntError;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// What a path of the run came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A file to run, all of it or the table or row at a line.
    Page { path: PathBuf, line: Option<usize> },
    /// A path that couldn't be read. The message names it.
    Unreadable { file: String, message: String },
    /// A line selector on something that isn't a page.
    NoMatch { file: String, line: usize },
}

/// Expands the paths into pages, in the order they run: the paths as they
/// were given, and the content of a directory by name.
pub fn find_pages(paths: &[PathBuf], recursive: bool, extension: &str) -> Vec<Entry> {
    let mut entries = Vec::new();
    for path in paths {
        visit(path, recursive, extension, &mut entries);
    }
    entries
}

fn visit(path: &Path, recursive: bool, extension: &str, entries: &mut Vec<Entry>) {
    let (path, line) = split_selector(path);
    let file = path.display().to_string();
    let metadata = match metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) => {
            entries.push(Entry::Unreadable {
                message: format!("{file}: {error}"),
                file,
            });
            return;
        }
    };
    if metadata.is_dir() && recursive {
        match get_list_of_files(&path) {
            Ok(paths) => paths
                .iter()
                .for_each(|path| visit(path, recursive, extension, entries)),
            Err(error) => entries.push(Entry::Unreadable {
                message: format!("{file}: {error:#}"),
                file,
            }),
        }
    } else if metadata.is_file() && has_extension(&path, extension) {
        entries.push(Entry::Page { path, line });
    } else if let Some(line) = line {
        entries.push(Entry::NoMatch { file, line });
    }
}

/// One of the parts that a run is split into, as in `2/4`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shard {
    /// Starts at 1.
    index: usize,
    count: usize,
}

/// How much of a run a shard is. `run_started` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Share {
    pub index: usize,
    pub count: usize,
    /// The pages of this shard. Unknown when the configuration is invalid.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<usize>,
    /// The pages of every shard together.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_files: Option<usize>,
}

impl Shard {
    /// What is known of a shard before its pages are.
    pub fn share(self) -> Share {
        Share {
            index: self.index,
            count: self.count,
            files: None,
            total_files: None,
        }
    }

    /// Keeps the pages of this shard. A page is whole in one shard, with
    /// every line selected in it. The pages are dealt in turn, by path, so
    /// the shards agree as long as they are given the same paths. What isn't
    /// a page is a problem with the run, and stays in every shard.
    pub fn select(self, entries: Vec<Entry>) -> (Vec<Entry>, Share) {
        let pages: BTreeSet<PathBuf> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Page { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect();
        let mine: BTreeSet<&PathBuf> = pages
            .iter()
            .enumerate()
            .filter(|(position, _)| position % self.count == self.index - 1)
            .map(|(_, path)| path)
            .collect();
        let share = Share {
            files: Some(mine.len()),
            total_files: Some(pages.len()),
            ..self.share()
        };
        let entries = entries
            .into_iter()
            .filter(|entry| match entry {
                Entry::Page { path, .. } => mine.contains(path),
                _ => true,
            })
            .collect();
        (entries, share)
    }
}

impl Display for Shard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.index, self.count)
    }
}

impl FromStr for Shard {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let shard = text.split_once('/').and_then(|(index, count)| {
            Some(Shard {
                index: index.parse().ok()?,
                count: count.parse().ok()?,
            })
        });
        match shard {
            Some(shard) if (1..=shard.count).contains(&shard.index) => Ok(shard),
            _ => Err("expected INDEX/COUNT with INDEX from 1 to COUNT, as in 2/4".to_string()),
        }
    }
}

/// Splits `file.md:12` into the path and the selected line.
pub fn split_selector(path: &Path) -> (PathBuf, Option<usize>) {
    if let Ok(line) = get_line_from_path(path) {
        if let Some(remaining) = path.to_string_lossy().strip_suffix(&format!(":{line}")) {
            return (PathBuf::from(remaining), Some(line));
        }
    }
    (path.to_path_buf(), None)
}

fn get_line_from_path(path: &Path) -> Result<usize, ParseIntError> {
    let line = path
        .display()
        .to_string()
        .chars()
        .rev()
        .take_while(|c| c.is_numeric())
        .collect::<String>()
        .chars()
        .rev()
        .collect::<String>();
    line.parse::<usize>()
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.to_string_lossy().to_lowercase().ends_with(extension)
}

/// The content of a directory, by name. The order that the system lists it
/// in changes from one machine to the other.
pub fn get_list_of_files(dir: impl AsRef<Path>) -> Result<Vec<PathBuf>> {
    let mut files = read_dir(dir.as_ref())?
        .map(|file| file.map(|file| file.path()))
        .collect::<Result<Vec<PathBuf>, std::io::Error>>()?;
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod test {
    use super::*;

    fn page(path: &str) -> Entry {
        page_at(path, None)
    }

    fn page_at(path: &str, line: Option<usize>) -> Entry {
        Entry::Page {
            path: PathBuf::from(path),
            line,
        }
    }

    fn shard(text: &str) -> Shard {
        text.parse().unwrap()
    }

    #[test]
    fn a_shard_is_an_index_from_one_to_the_count() {
        assert_eq!(Shard { index: 2, count: 4 }, shard("2/4"));
        assert_eq!("2/4", shard("2/4").to_string());
        for invalid in ["0/4", "5/4", "1/0", "2", "a/b", "1/2/3", "-1/2", ""] {
            assert!(invalid.parse::<Shard>().is_err(), "{invalid}");
        }
    }

    #[test]
    fn every_page_is_in_exactly_one_shard_whatever_the_order() {
        let entries: Vec<Entry> = ["d.md", "b.md", "e.md", "a.md", "c.md"]
            .into_iter()
            .map(page)
            .collect();
        let mut reversed = entries.clone();
        reversed.reverse();

        let (first, share) = shard("1/2").select(entries.clone());
        assert_eq!(vec![page("e.md"), page("a.md"), page("c.md")], first);
        assert_eq!((Some(3), Some(5)), (share.files, share.total_files));
        let (second, share) = shard("2/2").select(entries);
        assert_eq!(vec![page("d.md"), page("b.md")], second);
        assert_eq!((Some(2), Some(5)), (share.files, share.total_files));

        let (first, _) = shard("1/2").select(reversed);
        assert_eq!(vec![page("c.md"), page("a.md"), page("e.md")], first);
    }

    #[test]
    fn the_lines_selected_in_a_page_stay_together() {
        let entries = vec![
            page_at("a.md", Some(3)),
            page("b.md"),
            page_at("a.md", Some(9)),
        ];
        let (first, share) = shard("1/2").select(entries.clone());
        assert_eq!(
            vec![page_at("a.md", Some(3)), page_at("a.md", Some(9))],
            first
        );
        assert_eq!((Some(1), Some(2)), (share.files, share.total_files));
        assert_eq!(vec![page("b.md")], shard("2/2").select(entries).0);
    }

    #[test]
    fn a_shard_can_be_empty_and_problems_are_in_every_shard() {
        let missing = Entry::Unreadable {
            file: "missing.md".into(),
            message: "missing.md: not found".into(),
        };
        let entries = vec![page("a.md"), missing.clone()];
        let (third, share) = shard("3/3").select(entries.clone());
        assert_eq!(vec![missing.clone()], third);
        assert_eq!((Some(0), Some(1)), (share.files, share.total_files));
        assert_eq!(vec![page("a.md"), missing], shard("1/3").select(entries).0);
    }

    #[test]
    fn a_directory_is_listed_by_name() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("temoc-pages-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub"))?;
        for name in ["c.md", "a.md", "notes.txt", "sub/b.md"] {
            std::fs::write(dir.join(name), "")?;
        }
        let found = find_pages(std::slice::from_ref(&dir), true, "md");
        let expected: Vec<Entry> = ["a.md", "c.md", "sub/b.md"]
            .into_iter()
            .map(|name| Entry::Page {
                path: dir.join(name),
                line: None,
            })
            .collect();
        assert_eq!(expected, found);
        assert_eq!(
            Vec::<Entry>::new(),
            find_pages(std::slice::from_ref(&dir), false, "md")
        );
        std::fs::remove_dir_all(&dir)?;
        Ok(())
    }
}
