//! The movie list as folders: a tree made from each movie's folder path, what the list shows
//! of it (one folder at a time, or what a search finds), and natural sorting. Plain data:
//! nothing here knows where the movies come from.
//!
//! The tree is tidied for reading: a folder holding just one movie is left out (its movie is
//! listed a level up, as with archives of one movie each), and a folder holding nothing but
//! one folder is left out too (`disc/A/…` is listed as `A`). The outermost folders keep their
//! names either way.

use std::cmp::Ordering;
use std::collections::HashMap;

/// Movies from this many on get the folder view (for its search) without any folders too.
const MANY: usize = 100;

/// One folder. Node 0 is the top.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Folder {
    /// What it is called on screen.
    pub label: String,
    /// Its whole path (`Holidays/1998`), which identifies it; empty for the top.
    pub path: String,
    pub parent: usize,
    /// Folders in it, in order.
    pub folders: Vec<usize>,
    /// Movies in it (indices into the list the tree was made from), in order.
    pub movies: Vec<usize>,
    /// Movies in it and in all its folders.
    pub total: usize,
}

/// A row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Folder(usize),
    Movie(usize),
}

/// Folders and movies, and where the user is in them.
#[derive(Debug, Default)]
pub struct Folders {
    nodes: Vec<Folder>,
    /// Each movie's name in lower case, the folder it is listed in, and what tells it from
    /// another of the same name in that folder (the folder left out of the tree).
    movies: Vec<Listed>,
    /// Every movie, by name.
    order: Vec<usize>,
    /// The folder on screen.
    folder: usize,
    /// The row the keyboard is on.
    pub cursor: Option<usize>,
    /// A folder to open once it is there (remembered from the last visit).
    wanted: Option<String>,
    query: String,
    hits: Vec<usize>,
}

#[derive(Debug, Default)]
struct Listed {
    low: String,
    folder: usize,
    from: Option<String>,
}

impl Folders {
    /// The folders of `movies` (name and `/`-separated folder of each). The folder on screen
    /// stays if it is still there, as does the search.
    pub fn set<'a>(&mut self, movies: impl Iterator<Item = (&'a str, &'a str)>) {
        let here = self
            .wanted
            .take()
            .or_else(|| self.nodes.get(self.folder).map(|n| n.path.clone()));
        let names: Vec<(&str, &str)> = movies.collect();
        let mut nodes = vec![Folder::default()];
        let mut by_path: HashMap<String, usize> = HashMap::new();
        let mut raw_folder = Vec::with_capacity(names.len());
        for (i, (_, folder)) in names.iter().enumerate() {
            let mut at = 0;
            for part in folder.split('/').filter(|p| !p.is_empty()) {
                let path = if at == 0 {
                    part.to_string()
                } else {
                    format!("{}/{part}", nodes[at].path)
                };
                at = match by_path.get(&path) {
                    Some(&n) => n,
                    None => {
                        let n = nodes.len();
                        nodes.push(Folder {
                            label: folder_label(part),
                            path: path.clone(),
                            parent: at,
                            ..Folder::default()
                        });
                        nodes[at].folders.push(n);
                        by_path.insert(path, n);
                        n
                    }
                };
            }
            nodes[at].movies.push(i);
            raw_folder.push(at);
        }
        // Folders of one movie and nothing else, as they came.
        let single: Vec<bool> = nodes
            .iter()
            .map(|n| n.parent != 0 && n.folders.is_empty() && n.movies.len() == 1)
            .collect();
        // Parents come before their folders, so backwards is inside out.
        for n in (1..nodes.len()).rev() {
            let parent = nodes[n].parent;
            let outermost = parent == 0;
            if single[n] {
                let m = nodes[n].movies.remove(0);
                nodes[parent].movies.push(m);
                nodes[parent].folders.retain(|&f| f != n);
                continue;
            }
            if nodes[n].movies.is_empty()
                && let [only] = nodes[n].folders[..]
            {
                let inner = std::mem::take(&mut nodes[only]);
                for &f in &inner.folders {
                    nodes[f].parent = n;
                }
                if !outermost {
                    nodes[n].label = inner.label;
                }
                nodes[n].folders = inner.folders;
                nodes[n].movies = inner.movies;
            }
        }
        // One outermost folder and nothing beside it: the top is that folder.
        if nodes[0].movies.is_empty()
            && let [only] = nodes[0].folders[..]
        {
            let inner = std::mem::take(&mut nodes[only]);
            for &f in &inner.folders {
                nodes[f].parent = 0;
            }
            nodes[0].folders = inner.folders;
            nodes[0].movies = inner.movies;
        }

        let mut order: Vec<usize> = (0..names.len()).collect();
        order.sort_by(|&a, &b| {
            natural(names[a].0, names[b].0).then_with(|| natural(names[a].1, names[b].1))
        });
        let mut rank = vec![0; names.len()];
        for (r, &m) in order.iter().enumerate() {
            rank[m] = r;
        }
        let mut movies: Vec<Listed> = names
            .iter()
            .map(|(name, _)| Listed {
                low: name.to_lowercase(),
                ..Listed::default()
            })
            .collect();
        for n in (0..nodes.len()).rev() {
            let mut folders = std::mem::take(&mut nodes[n].folders);
            folders.sort_by(|&a, &b| natural(&nodes[a].label, &nodes[b].label));
            let mut list = std::mem::take(&mut nodes[n].movies);
            list.sort_by_key(|&m| rank[m]);
            for &m in &list {
                movies[m].folder = n;
            }
            let alike = list.chunk_by(|&a, &b| movies[a].low == movies[b].low);
            let alike: Vec<&[usize]> = alike.collect();
            for same in alike {
                if same.len() > 1 {
                    for &m in same {
                        let raw = names[m].1.rsplit('/').next().unwrap_or_default();
                        movies[m].from = Some(folder_label(raw));
                    }
                }
            }
            nodes[n].total = list.len() + folders.iter().map(|&f| nodes[f].total).sum::<usize>();
            nodes[n].folders = folders;
            nodes[n].movies = list;
        }
        *self = Folders {
            nodes,
            movies,
            order,
            query: std::mem::take(&mut self.query),
            ..Folders::default()
        };
        if let Some(path) = here.filter(|p| !p.is_empty()) {
            let at = self.reachable().find(|&n| self.nodes[n].path == path);
            match at {
                Some(n) => self.folder = n,
                None => self.wanted = Some(path),
            }
        }
        self.find();
    }

    /// The folders that are shown, the top first.
    fn reachable(&self) -> impl Iterator<Item = usize> + '_ {
        let mut todo = vec![0];
        std::iter::from_fn(move || {
            let n = todo.pop()?;
            todo.extend(&self.nodes.get(n)?.folders);
            Some(n)
        })
    }

    /// Whether to show folders and a search at all: there is more than one folder, or a lot
    /// to look through. Else a plain list does.
    pub fn worthwhile(&self) -> bool {
        !self.top().folders.is_empty() || self.movies.len() >= MANY
    }

    fn top(&self) -> &Folder {
        const EMPTY: &Folder = &Folder {
            label: String::new(),
            path: String::new(),
            parent: 0,
            folders: Vec::new(),
            movies: Vec::new(),
            total: 0,
        };
        self.nodes.first().unwrap_or(EMPTY)
    }

    /// Open the folder `path` when it is there (now, or after a later [`Self::set`]).
    #[cfg_attr(not(any(test, target_arch = "wasm32")), allow(dead_code))]
    pub fn want(&mut self, path: String) {
        self.wanted = Some(path);
    }

    /// A folder by its number ([`Item::Folder`]).
    pub fn folder(&self, n: usize) -> Option<&Folder> {
        self.nodes.get(n)
    }

    /// The folder on screen.
    pub fn here(&self) -> &Folder {
        self.nodes.get(self.folder).unwrap_or_else(|| self.top())
    }

    /// The folders from the top (not included) to folder `n`.
    fn trail(&self, mut n: usize) -> Vec<usize> {
        let mut out = Vec::new();
        while n != 0 && n < self.nodes.len() {
            out.push(n);
            n = self.nodes[n].parent;
        }
        out.reverse();
        out
    }

    /// The folders from the top (not included) to the one on screen.
    pub fn crumbs(&self) -> Vec<usize> {
        self.trail(self.folder)
    }

    /// Where movie `m` is listed: `Holidays › 1998`.
    pub fn place(&self, m: usize) -> String {
        let Some(l) = self.movies.get(m) else {
            return String::new();
        };
        let labels: Vec<&str> = self
            .trail(l.folder)
            .into_iter()
            .map(|n| self.nodes[n].label.as_str())
            .collect();
        labels.join(" › ")
    }

    /// What tells movie `m` from others of the same name in its folder, if there are any.
    pub fn from(&self, m: usize) -> Option<&str> {
        self.movies.get(m)?.from.as_deref()
    }

    /// Open folder `n`, the keyboard on the folder just left when that is in it, else (opened
    /// with the keyboard) on its first row.
    pub fn open(&mut self, n: usize, keyboard: bool) {
        if n >= self.nodes.len() {
            return;
        }
        let was = self.trail(self.folder);
        self.folder = n;
        self.wanted = None;
        let left = self.nodes[n].folders.iter().position(|f| was.contains(f));
        self.cursor = left.or((keyboard && self.count() > 0).then_some(0));
    }

    /// Up to the folder this one is in; whether there is one.
    pub fn up(&mut self) -> bool {
        if self.folder == 0 || self.searching() {
            return false;
        }
        self.open(self.nodes[self.folder].parent, true);
        true
    }

    /// Show the folder movie `m` is in, the keyboard on it (a search stays on screen).
    pub fn reveal(&mut self, m: usize) {
        let Some(l) = self.movies.get(m) else {
            return;
        };
        self.folder = l.folder;
        self.wanted = None;
        self.cursor = (0..self.count()).find(|&r| self.item(r) == Some(Item::Movie(m)));
    }

    /// Search every movie for the words of `query`; none: back to the folders. Whether that
    /// changed anything.
    pub fn search(&mut self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        if q == self.query {
            return false;
        }
        self.query = q;
        self.cursor = None;
        self.find();
        true
    }

    pub fn searching(&self) -> bool {
        !self.query.is_empty()
    }

    /// The movies with every word of the query in their name, then those with some in their
    /// name and the others in those of their folders, then those with all in their folders'
    /// names only, each by name.
    fn find(&mut self) {
        self.hits.clear();
        if self.query.is_empty() {
            return;
        }
        let words: Vec<&str> = self.query.split_whitespace().collect();
        let places: Vec<String> = (0..self.nodes.len())
            .map(|n| {
                let t = self.trail(n);
                let l: Vec<&str> = t.iter().map(|&n| self.nodes[n].label.as_str()).collect();
                l.join("\n").to_lowercase()
            })
            .collect();
        let (mut rest, mut inside) = (Vec::new(), Vec::new());
        for &m in &self.order {
            let l = &self.movies[m];
            if words.iter().all(|w| l.low.contains(w)) {
                self.hits.push(m);
            } else if words
                .iter()
                .all(|w| l.low.contains(w) || places[l.folder].contains(w))
            {
                if words.iter().any(|w| l.low.contains(w)) {
                    rest.push(m);
                } else {
                    inside.push(m);
                }
            }
        }
        self.hits.append(&mut rest);
        self.hits.append(&mut inside);
    }

    /// Rows on screen.
    pub fn count(&self) -> usize {
        if self.searching() {
            self.hits.len()
        } else {
            let h = self.here();
            h.folders.len() + h.movies.len()
        }
    }

    /// Row `row` on screen: what a search found, or the open folder's folders, then movies.
    pub fn item(&self, row: usize) -> Option<Item> {
        if self.searching() {
            return self.hits.get(row).map(|&m| Item::Movie(m));
        }
        let h = self.here();
        match h.folders.get(row) {
            Some(&f) => Some(Item::Folder(f)),
            None => h.movies.get(row - h.folders.len()).map(|&m| Item::Movie(m)),
        }
    }
}

/// A folder's name on screen: an archive's without `.zip`.
fn folder_label(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((n, e)) if !n.is_empty() && e.eq_ignore_ascii_case("zip") => n.to_string(),
        _ => name.to_string(),
    }
}

/// The number at the start of `s` without its leading zeros, and what follows it.
fn number(s: &str) -> (&str, &str) {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (n, rest) = s.split_at(end);
    (n.trim_start_matches('0'), rest)
}

/// Compare names as people sort them: case ignored, numbers by their value (`Part 2` before
/// `part 10`).
pub fn natural(a: &str, b: &str) -> Ordering {
    let (la, lb) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (la.as_str(), lb.as_str());
    loop {
        let (Some(c), Some(d)) = (x.chars().next(), y.chars().next()) else {
            // The shorter first; equal but for case or leading zeros: some fixed order.
            return x.len().cmp(&y.len()).then_with(|| a.cmp(b));
        };
        if c.is_ascii_digit() && d.is_ascii_digit() {
            let ((m, x2), (n, y2)) = (number(x), number(y));
            let o = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
            if o != Ordering::Equal {
                return o;
            }
            (x, y) = (x2, y2);
        } else if c != d {
            return c.cmp(&d);
        } else {
            (x, y) = (&x[c.len_utf8()..], &y[d.len_utf8()..]);
        }
    }
}

/// The movie a link names (`?movie=`): the one at that path (`Holidays/1998/Beach.3mm`,
/// with or without the extension), else at it but for case, else the first of that name,
/// case ignored. `movies`: name and path of each.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn named<'a>(movies: impl Iterator<Item = (&'a str, &'a str)>, want: &str) -> Option<usize> {
    let low = want.to_lowercase();
    let stem = |path: &str| path.rsplit_once('.').map(|(p, _)| p.to_string());
    let rank = |name: &str, path: &str| {
        let path_low = path.to_lowercase();
        Some(if path == want {
            0
        } else if stem(path).as_deref() == Some(want) {
            1
        } else if path_low == low {
            2
        } else if stem(&path_low).as_ref() == Some(&low) {
            3
        } else if name.to_lowercase() == low {
            4
        } else {
            return None;
        })
    };
    movies
        .enumerate()
        .filter_map(|(i, (name, path))| Some((rank(name, path)?, i)))
        .min()
        .map(|(_, i)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOVIES: &[(&str, &str)] = &[
        ("Moon", "Samples"),
        ("Desert", "Samples"),
        ("Robot 10", "Club/boxA/A/robot10.zip"),
        ("robot 2", "Club/boxA/A/robot2.ZIP"),
        ("Apple", "Club/boxA/A/pack.zip"),
        ("Pear", "Club/boxA/A/pack.zip"),
        ("Bee", "Club/boxB/B/bee.zip"),
        ("Bee", "Club/boxB/B/bee-again.zip"),
        ("Boat", "Club/boxB/B/boat.zip"),
    ];

    fn rows(f: &Folders) -> Vec<String> {
        (0..f.count())
            .map(|r| match f.item(r).unwrap() {
                Item::Folder(n) => {
                    let n = f.folder(n).unwrap();
                    format!("[{} {}]", n.label, n.total)
                }
                Item::Movie(m) => MOVIES[m].0.to_string(),
            })
            .collect()
    }

    fn folders() -> Folders {
        let mut f = Folders::default();
        f.set(MOVIES.iter().copied());
        f
    }

    fn enter(f: &mut Folders, label: &str) {
        let n = (0..f.count())
            .find_map(|r| match f.item(r) {
                Some(Item::Folder(n)) if f.folder(n).unwrap().label == label => Some(n),
                _ => None,
            })
            .unwrap();
        f.open(n, true);
    }

    #[test]
    fn a_tidy_tree() {
        let mut f = folders();
        assert!(f.worthwhile());
        assert_eq!(rows(&f), ["[Club 7]", "[Samples 2]"]);
        enter(&mut f, "Club");
        assert_eq!(rows(&f), ["[A 4]", "[B 3]"]);
        enter(&mut f, "A");
        // Archives of one movie are the movie; numbers sort by value.
        assert_eq!(rows(&f), ["[pack 2]", "robot 2", "Robot 10"]);
        assert_eq!(f.place(3), "Club › A");
        assert_eq!(f.place(4), "Club › A › pack");
        assert_eq!(f.from(3), None);
        enter(&mut f, "pack");
        assert_eq!(rows(&f), ["Apple", "Pear"]);
        assert_eq!(f.crumbs().len(), 3);
        // Going up lands on the folder left.
        assert!(f.up());
        assert_eq!(f.cursor, Some(0));
        assert!(f.up());
        assert!(f.up());
        assert_eq!(f.cursor, Some(0));
        assert!(!f.up());
        // Two of one name in a folder are told apart by their archives.
        assert_eq!(f.from(6), Some("bee"));
        assert_eq!(f.from(7), Some("bee-again"));
        assert_eq!(f.from(8), None);
    }

    #[test]
    fn one_folder_is_a_plain_list() {
        let mut f = Folders::default();
        assert!(!f.worthwhile() && f.count() == 0 && f.item(0).is_none());
        f.set([("b", "Samples"), ("a", "Samples")].into_iter());
        assert!(!f.worthwhile());
        assert_eq!(
            (f.item(0), f.item(1)),
            (Some(Item::Movie(1)), Some(Item::Movie(0)))
        );
        // A set of one movie keeps its folder beside others.
        f.set([("b", "One"), ("a", "Two")].into_iter());
        assert!(f.worthwhile());
        assert_eq!(f.count(), 2);
        // Loose movies beside a folder.
        f.set([("b", ""), ("a", "Two/x")].into_iter());
        assert!(f.worthwhile());
        // A folder left with one movie stays.
        f.set([("b", "X/one.zip"), ("a", "Y/two.zip")].into_iter());
        assert_eq!(f.count(), 2);
        assert!(matches!(f.item(1), Some(Item::Folder(_))));
        // A lot of movies get the search.
        let many: Vec<String> = (0..MANY).map(|i| format!("m{i}")).collect();
        f.set(many.iter().map(|n| (n.as_str(), "All")));
        assert!(f.worthwhile());
        assert_eq!(f.count(), MANY);
    }

    #[test]
    fn searching() {
        let mut f = folders();
        assert!(f.search(" Robot "));
        assert!(!f.search("robot"));
        assert_eq!(rows(&f), ["robot 2", "Robot 10"]);
        // Words of the folders too: after the hits by name, and those by some of the name.
        f.search("bee club");
        assert_eq!(rows(&f).len(), 2);
        f.search("pack");
        assert_eq!(rows(&f), ["Apple", "Pear"]);
        f.search("b");
        assert_eq!(
            rows(&f),
            ["Bee", "Bee", "Boat", "robot 2", "Robot 10", "Apple", "Pear"]
        );
        f.search("e a");
        assert_eq!(rows(&f)[..3], ["Apple", "Pear", "Desert"]);
        f.search("samples moon");
        assert_eq!(rows(&f), ["Moon"]);
        f.search("samples bee");
        assert_eq!(f.count(), 0);
        // A hit opened, then the search cleared: its folder shows.
        f.search("pear");
        f.reveal(5);
        assert_eq!(f.cursor, Some(0));
        f.search("");
        f.reveal(5);
        assert_eq!(f.here().label, "pack");
        assert_eq!(f.cursor, Some(1));
    }

    #[test]
    fn the_open_folder_is_kept() {
        let mut f = Folders::default();
        f.want("Club/boxB".into());
        f.set(MOVIES[..2].iter().copied());
        assert_eq!(f.here().path, "");
        f.set(MOVIES.iter().copied());
        assert_eq!(f.here().label, "B");
        assert_eq!(f.here().path, "Club/boxB");
        f.set(MOVIES[2..].iter().copied());
        assert_eq!(f.here().label, "B");
        f.open(0, false);
        assert_eq!(f.cursor, Some(1));
        f.set(MOVIES.iter().copied());
        assert_eq!(f.here().path, "");
    }

    #[test]
    fn natural_order() {
        let mut v = vec![
            "b", "Part 10", "part 2", "part 02", "É", "a", "Part 2b", "9", "10",
        ];
        v.sort_by(|a, b| natural(a, b));
        assert_eq!(
            v,
            [
                "9", "10", "a", "b", "part 02", "part 2", "Part 2b", "Part 10", "É"
            ]
        );
        assert_eq!(natural("x", "x"), Ordering::Equal);
    }

    #[test]
    fn links() {
        let l = [
            ("Moon", "samples/MOON.3MM"),
            ("Bee", "Club/b#1/Bee.3mm"),
            ("Moon", "Club/Moon.vmm"),
        ];
        let find = |w| named(l.iter().copied(), w);
        assert_eq!(find("moon"), Some(0));
        assert_eq!(find("club/moon"), Some(2));
        assert_eq!(find("Club/b#1/bee.3MM"), Some(1));
        assert_eq!(find("Club/Bee"), None);
        // A movie whose path is exactly that, however many are like it but for case, and
        // whatever else has that name.
        let l = [
            ("tour", "Samples/tour.3mm"),
            ("Tour", "Club/Tour.3mm"),
            ("tour", "Club/tour.3mm"),
            ("tour", "Club/tour.vmm"),
            ("Club/tour", "x/Club/tour.3mm"),
        ];
        let find = |w| named(l.iter().copied(), w);
        assert_eq!(find("Club/tour.3mm"), Some(2));
        assert_eq!(find("Club/Tour.3mm"), Some(1));
        assert_eq!(find("Club/tour.vmm"), Some(3));
        assert_eq!(find("Club/tour"), Some(2));
        assert_eq!(find("CLUB/TOUR.VMM"), Some(3));
        assert_eq!(find("club/tour"), Some(1));
        assert_eq!(find("Tour"), Some(0));
    }
}
