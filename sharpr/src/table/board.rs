//! The board: cards, piles, drawing order, selection and layout Undo.
//!
//! Everything here is in world units and independent of GTK. Card ids are
//! indexes into the board's card list and never change; pile ids are handed
//! out once and never reused within a board.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::geom::Rect;
use super::grid::SpatialGrid;
use super::layout::{
    card_size, pile_layout, shelf_pack, starting_grid, FOLDED_H, FOLDED_W, GRID_GAP, PILE_PAD,
};

pub type CardId = u32;
pub type PileId = u32;

/// Layout Undo keeps this many steps (canvas-design.md §2.4).
const UNDO_DEPTH: usize = 100;
/// A card dragged this far (world units) past its pile's edge leaves it.
const DETACH_MARGIN: f64 = 24.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub rect: Rect,
    /// The image's own pixel size.
    pub image: (u32, u32),
    pub pile: Option<PileId>,
    pub path: PathBuf,
    live: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pile {
    pub id: PileId,
    pub frame: Rect,
    pub members: Vec<CardId>,
    /// The user's own name; empty while unnamed. Never written by grouping.
    pub title: String,
    /// Collapsed to a compact chip; its cards are hidden and not hit.
    pub folded: bool,
    /// Made by first-open grouping or Auto-Group, so it may carry a
    /// suggested label (D54). A user-made pile never gets one.
    pub auto: bool,
    /// The suggested label (`~ Mountain dawn`), shown only while unnamed.
    pub suggested: Option<String>,
    /// The best label's score once scored; `None` until (re)scored.
    pub confidence: Option<f32>,
}

impl Pile {
    fn new(id: PileId, frame: Rect) -> Self {
        Self {
            id,
            frame,
            members: Vec::new(),
            title: String::new(),
            folded: false,
            auto: false,
            suggested: None,
            confidence: None,
        }
    }

    /// The header text before the count: the user's title, else a
    /// suggested label marked with `~`, else nothing.
    pub fn display_title(&self) -> Option<String> {
        if !self.title.is_empty() {
            Some(self.title.clone())
        } else {
            self.suggested.as_ref().map(|label| format!("~ {label}"))
        }
    }

    /// What Save Pile as Bucket… offers as the name.
    pub fn bucket_name(&self) -> String {
        if !self.title.is_empty() {
            self.title.clone()
        } else {
            self.suggested.clone().unwrap_or_default()
        }
    }
}

/// A pile as persisted for a Workbench (positions in world units).
#[derive(Clone, Debug, PartialEq)]
pub struct SavedPile {
    pub id: PileId,
    pub title: String,
    pub auto: bool,
    pub suggested: Option<String>,
    pub confidence: Option<f32>,
    pub folded: bool,
    pub frame: Rect,
}

/// A card's persisted place: its top-left corner, pile and drawing rank.
#[derive(Clone, Debug, PartialEq)]
pub struct SavedCard {
    pub id: CardId,
    pub at: (f64, f64),
    pub pile: Option<PileId>,
    pub z: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SavedLayout {
    pub piles: Vec<SavedPile>,
    pub cards: Vec<SavedCard>,
}

/// A pile that first-open grouping wants made.
#[derive(Clone, Debug, PartialEq)]
pub struct PlannedPile {
    pub members: Vec<CardId>,
    pub title: String,
    pub folded: bool,
    pub auto: bool,
}

/// Something drawn at the top level: a loose card or a whole pile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Item {
    Card(CardId),
    Pile(PileId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Card(CardId),
    /// The pile's frame (header or padding), not one of its cards.
    Pile(PileId),
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// What dropping dragged cards did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropped {
    NewPile(PileId),
    JoinedPile(PileId),
    Loose,
}

/// Everything Undo restores.
#[derive(Clone, PartialEq)]
struct Layout {
    rects: Vec<Rect>,
    pile_of: Vec<Option<PileId>>,
    piles: Vec<Pile>,
    order: Vec<Item>,
}

pub struct Board {
    cards: Vec<Card>,
    piles: Vec<Pile>,
    /// Top-level items, bottom to top.
    order: Vec<Item>,
    /// Per card: (rank of its top-level item, index inside its pile).
    rank: Vec<(u32, u32)>,
    grid: SpatialGrid,
    next_pile: PileId,
    pub selection: BTreeSet<CardId>,
    pub focus: Option<CardId>,
    pub pile_focus: Option<PileId>,
    undo: Vec<(String, Layout)>,
    redo: Vec<(String, Layout)>,
    scratch: Vec<u32>,
}

impl Board {
    /// A board with one card per image size, laid out in a grid.
    pub fn new(images: &[(u32, u32)]) -> Self {
        let sizes: Vec<_> = images.iter().map(|&(w, h)| card_size(w, h)).collect();
        let rects = starting_grid(&sizes);
        let cards: Vec<Card> = images
            .iter()
            .zip(rects)
            .map(|(&image, rect)| Card {
                rect,
                image,
                pile: None,
                path: PathBuf::new(),
                live: true,
            })
            .collect();
        let mut board = Self {
            order: (0..cards.len() as u32).map(Item::Card).collect(),
            rank: Vec::new(),
            cards,
            piles: Vec::new(),
            grid: SpatialGrid::default(),
            next_pile: 1,
            selection: BTreeSet::new(),
            focus: None,
            pile_focus: None,
            undo: Vec::new(),
            redo: Vec::new(),
            scratch: Vec::new(),
        };
        for id in 0..board.cards.len() as u32 {
            board.grid.insert(id, &board.cards[id as usize].rect);
        }
        board.rerank();
        board
    }

    /// Every card ever on the board, live or not: ids run below this.
    pub fn card_count(&self) -> usize {
        self.cards.len()
    }

    pub fn len(&self) -> usize {
        self.live_cards().count()
    }

    pub fn is_empty(&self) -> bool {
        self.live_cards().next().is_none()
    }

    pub fn card(&self, id: CardId) -> &Card {
        &self.cards[id as usize]
    }

    pub fn live_cards(&self) -> impl Iterator<Item = CardId> + '_ {
        self.cards
            .iter()
            .enumerate()
            .filter(|(_, card)| card.live)
            .map(|(id, _)| id as CardId)
    }

    pub fn is_live(&self, id: CardId) -> bool {
        self.card(id).live
    }

    pub fn set_image_size(&mut self, id: CardId, size: (u32, u32)) {
        self.cards[id as usize].image = size;
    }

    pub fn set_path(&mut self, id: CardId, path: PathBuf) {
        self.cards[id as usize].path = path;
    }

    pub fn id_for(&self, path: &Path) -> Option<CardId> {
        self.cards
            .iter()
            .enumerate()
            .filter(|(_, card)| card.path == path)
            .max_by_key(|(_, card)| card.live)
            .map(|(id, _)| id as CardId)
    }

    /// History references stable card IDs. Rebinding an ID updates every layout.
    pub fn rename_path(&mut self, old: &Path, new: PathBuf) -> Option<CardId> {
        let id = self.id_for(old)?;
        self.set_path(id, new);
        Some(id)
    }

    /// Leave the card's layout slot and pile order available for file-job Undo.
    pub fn set_live(&mut self, path: &Path, live: bool) -> Option<CardId> {
        let id = self.id_for(path)?;
        self.cards[id as usize].live = live;
        self.sync_grid(id);
        if !live {
            self.selection.remove(&id);
            if self.focus == Some(id) {
                self.focus = None;
            }
            if self
                .pile_focus
                .and_then(|pid| self.pile(pid))
                .is_some_and(|pile| !self.pile_has_live_cards(pile))
            {
                self.pile_focus = None;
            }
        }
        Some(id)
    }

    /// Crop creates a file. Extend layout snapshots so layout Undo keeps it.
    pub fn add_copy(&mut self, source: CardId, path: PathBuf, image: (u32, u32)) -> CardId {
        let id = self.cards.len() as CardId;
        let (w, h) = card_size(image.0, image.1);
        let adjacent = |source: Rect| Rect::new(source.right() + GRID_GAP, source.y, w, h);
        let rect = adjacent(self.card(source).rect);
        let pile = self.card(source).pile;
        for (_, layout) in self.undo.iter_mut().chain(&mut self.redo) {
            layout.rects.push(adjacent(layout.rects[source as usize]));
            let parent = layout.pile_of[source as usize];
            layout.pile_of.push(parent);
            if let Some(pile) = layout.piles.iter_mut().find(|pile| Some(pile.id) == parent) {
                pile.members.push(id);
                pile.frame = pile
                    .frame
                    .union(&layout.rects[id as usize].inflated(PILE_PAD));
            } else {
                layout.order.push(Item::Card(id));
            }
        }
        self.cards.push(Card {
            rect,
            image,
            pile,
            path,
            live: true,
        });
        if let Some(pid) = pile {
            if let Some(pile) = self.pile_mut(pid) {
                pile.members.push(id);
            }
            self.membership_changed(pid);
            self.reflow(pid);
        } else {
            self.order.push(Item::Card(id));
        }
        self.sync_grid(id);
        self.rerank();
        id
    }

    /// Adds a loose card for a file that arrived, top-left at `at`. Layout
    /// history keeps it where it was placed.
    pub fn add_card(&mut self, path: PathBuf, image: (u32, u32), at: (f64, f64)) -> CardId {
        let id = self.cards.len() as CardId;
        let (w, h) = card_size(image.0, image.1);
        let rect = Rect::new(at.0, at.1, w, h);
        for (_, layout) in self.undo.iter_mut().chain(&mut self.redo) {
            layout.rects.push(rect);
            layout.pile_of.push(None);
            layout.order.push(Item::Card(id));
        }
        self.cards.push(Card {
            rect,
            image,
            pile: None,
            path,
            live: true,
        });
        self.order.push(Item::Card(id));
        self.sync_grid(id);
        self.rerank();
        id
    }

    /// Brings a card back as a loose card at `at` (an arrived file that
    /// was held off the board), on top of everything.
    pub fn place(&mut self, id: CardId, at: (f64, f64)) {
        self.detach(&[id]);
        let card = &mut self.cards[id as usize];
        card.rect = Rect::new(at.0, at.1, card.rect.w, card.rect.h);
        let rect = card.rect;
        // Placing is no layout step: history keeps it where it lands.
        for (_, layout) in self.undo.iter_mut().chain(&mut self.redo) {
            let was = layout.pile_of[id as usize].take();
            if let Some(pile) = layout.piles.iter_mut().find(|p| Some(p.id) == was) {
                pile.members.retain(|&m| m != id);
            }
            layout.rects[id as usize] = rect;
            if !layout.order.contains(&Item::Card(id)) {
                layout.order.push(Item::Card(id));
            }
        }
        let card = &mut self.cards[id as usize];
        card.live = true;
        self.order.push(Item::Card(id));
        self.sync_grid(id);
        self.rerank();
    }

    /// Brings a held-off card back beside `parent`, inside its pile if it
    /// has one: an edit Sharpr made of `parent`. Like `place`, no layout
    /// step; history keeps it loose where it lands.
    pub fn place_beside(&mut self, id: CardId, parent: CardId) {
        let target = self.card(parent).rect;
        self.place(id, (target.right() + GRID_GAP, target.y));
        let Some(pid) = self.card(parent).pile else {
            return;
        };
        self.order.retain(|item| *item != Item::Card(id));
        self.cards[id as usize].pile = Some(pid);
        if let Some(pile) = self.pile_mut(pid) {
            pile.members.push(id);
        }
        self.membership_changed(pid);
        self.reflow(pid);
        self.sync_grid(id);
        self.rerank();
    }

    /// Whether the card takes part in hit tests, lasso and keyboard focus:
    /// live and not hidden inside a folded pile.
    pub fn is_shown(&self, id: CardId) -> bool {
        let card = &self.cards[id as usize];
        card.live
            && !card
                .pile
                .and_then(|pid| self.pile(pid))
                .is_some_and(|pile| pile.folded)
    }

    fn sync_grid(&mut self, id: CardId) {
        if self.is_shown(id) {
            let rect = self.cards[id as usize].rect;
            self.grid.insert(id, &rect);
        } else {
            self.grid.remove(id);
        }
    }

    /// A pile's cards changed: a suggested label no longer describes it,
    /// so clear it for rescoring. A user's title is never touched.
    fn membership_changed(&mut self, pid: PileId) {
        if let Some(pile) = self.pile_mut(pid) {
            if pile.auto {
                pile.suggested = None;
                pile.confidence = None;
            }
        }
    }

    pub fn piles(&self) -> &[Pile] {
        &self.piles
    }

    pub fn pile(&self, id: PileId) -> Option<&Pile> {
        self.piles.iter().find(|p| p.id == id)
    }

    fn pile_mut(&mut self, id: PileId) -> Option<&mut Pile> {
        self.piles.iter_mut().find(|p| p.id == id)
    }

    pub fn rename_pile(&mut self, id: PileId, title: String) {
        let Some(pile) = self.pile(id) else { return };
        if pile.title == title {
            return;
        }
        self.checkpoint_named("Rename pile");
        if let Some(pile) = self.pile_mut(id) {
            pile.title = title;
        }
    }

    /// The rectangle holding every card and pile.
    pub fn bounds(&self) -> Rect {
        Rect::bounds(
            self.live_cards()
                .filter(|&id| self.is_shown(id))
                .map(|id| self.card(id).rect)
                .chain(
                    self.piles
                        .iter()
                        .filter(|p| self.pile_has_live_cards(p))
                        .map(|p| p.frame),
                ),
        )
        .unwrap_or_default()
    }

    fn pile_has_live_cards(&self, pile: &Pile) -> bool {
        pile.members.iter().any(|&id| self.is_live(id))
    }

    fn rerank(&mut self) {
        self.rank.resize(self.cards.len(), (0, 0));
        for (rank, item) in self.order.iter().enumerate() {
            match *item {
                Item::Card(id) => self.rank[id as usize] = (rank as u32, 0),
                Item::Pile(pid) => {
                    if let Some(pile) = self.piles.iter().find(|p| p.id == pid) {
                        for (i, &member) in pile.members.iter().enumerate() {
                            self.rank[member as usize] = (rank as u32, i as u32 + 1);
                        }
                    }
                }
            }
        }
    }

    fn item_of(&self, id: CardId) -> Item {
        match self.cards[id as usize].pile {
            Some(pid) => Item::Pile(pid),
            None => Item::Card(id),
        }
    }

    /// Top-level items touching `area`, bottom to top: the draw list.
    pub fn visible(&mut self, area: &Rect, out: &mut Vec<Item>) {
        out.clear();
        let mut ids = std::mem::take(&mut self.scratch);
        self.grid.query(area, &mut ids);
        let mut keyed: Vec<(u32, Item)> = Vec::with_capacity(ids.len() + self.piles.len());
        for &id in &ids {
            let card = &self.cards[id as usize];
            if card.pile.is_none() && card.rect.intersects(area) {
                keyed.push((self.rank[id as usize].0, Item::Card(id)));
            }
        }
        self.scratch = ids;
        for pile in &self.piles {
            if pile.frame.intersects(area) && self.pile_has_live_cards(pile) {
                if let Some(&first) = pile.members.first() {
                    keyed.push((self.rank[first as usize].0, Item::Pile(pile.id)));
                }
            }
        }
        keyed.sort_unstable_by_key(|&(rank, _)| rank);
        out.extend(keyed.into_iter().map(|(_, item)| item));
    }

    /// Every card whose rectangle touches `area`, in id order.
    pub fn cards_in(&mut self, area: &Rect) -> Vec<CardId> {
        let mut ids = std::mem::take(&mut self.scratch);
        self.grid.query(area, &mut ids);
        let found = ids
            .iter()
            .copied()
            .filter(|&id| self.cards[id as usize].rect.intersects(area))
            .collect();
        self.scratch = ids;
        found
    }

    /// What is at world point `at`: the topmost card, else a pile frame.
    pub fn hit(&mut self, at: (f64, f64)) -> Hit {
        self.hit_excluding(at, &[])
    }

    /// What is at `at` ignoring the cards in `skip`: where dragged cards
    /// would land.
    pub fn hit_excluding(&mut self, at: (f64, f64), skip: &[CardId]) -> Hit {
        let probe = Rect::new(at.0, at.1, 0.0, 0.0);
        let mut ids = std::mem::take(&mut self.scratch);
        self.grid.query(&probe, &mut ids);
        let top = ids
            .iter()
            .copied()
            .filter(|id| !skip.contains(id) && self.cards[*id as usize].rect.contains(at))
            .max_by_key(|&id| self.rank[id as usize]);
        self.scratch = ids;
        if let Some(id) = top {
            return Hit::Card(id);
        }
        self.piles
            .iter()
            .filter(|p| {
                p.frame.contains(at)
                    && p.members
                        .iter()
                        .any(|m| self.is_live(*m) && !skip.contains(m))
            })
            .max_by_key(|p| p.members.first().map(|&m| self.rank[m as usize].0))
            .map_or(Hit::Empty, |p| Hit::Pile(p.id))
    }

    /// Records the layout for Undo. Call once before each user change.
    #[cfg(test)]
    pub fn checkpoint(&mut self) {
        self.checkpoint_named("Layout");
    }

    pub fn checkpoint_named(&mut self, name: impl Into<String>) {
        let layout = self.layout();
        if self.undo.last().is_some_and(|(_, last)| *last == layout) {
            return;
        }
        self.undo.push((name.into(), layout));
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    fn layout(&self) -> Layout {
        Layout {
            rects: self.cards.iter().map(|c| c.rect).collect(),
            pile_of: self.cards.iter().map(|c| c.pile).collect(),
            piles: self.piles.clone(),
            order: self.order.clone(),
        }
    }

    fn restore(&mut self, layout: Layout) {
        for (id, card) in self.cards.iter_mut().enumerate() {
            card.rect = layout.rects[id];
            card.pile = layout.pile_of[id];
        }
        self.piles = layout.piles;
        self.order = layout.order;
        for id in 0..self.cards.len() as CardId {
            self.sync_grid(id);
        }
        if self.pile_focus.is_some_and(|pid| self.pile(pid).is_none()) {
            self.pile_focus = None;
        }
        self.rerank();
    }

    pub fn undo(&mut self) -> Option<String> {
        let (name, layout) = self.undo.pop()?;
        self.redo.push((name.clone(), self.layout()));
        self.restore(layout);
        Some(name)
    }

    pub fn redo(&mut self) -> Option<String> {
        let (name, layout) = self.redo.pop()?;
        self.undo.push((name.clone(), self.layout()));
        self.restore(layout);
        Some(name)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Puts the items holding `ids` on top, keeping their order.
    pub fn raise(&mut self, ids: &[CardId]) {
        let lifted: Vec<Item> = {
            let mut seen = Vec::new();
            for &id in ids {
                let item = self.item_of(id);
                if !seen.contains(&item) {
                    seen.push(item);
                }
            }
            seen
        };
        self.order.retain(|item| !lifted.contains(item));
        self.order.extend(lifted);
        self.rerank();
    }

    pub fn raise_pile(&mut self, pid: PileId) {
        self.order.retain(|item| *item != Item::Pile(pid));
        self.order.push(Item::Pile(pid));
        self.rerank();
    }

    /// Moves cards by (`dx`, `dy`) world units, live during a drag. Pile
    /// membership is decided when they are dropped.
    pub fn move_cards(&mut self, ids: &[CardId], dx: f64, dy: f64) {
        for &id in ids {
            let card = &mut self.cards[id as usize];
            card.rect = card.rect.translated(dx, dy);
            self.sync_grid(id);
        }
    }

    pub fn move_pile(&mut self, pid: PileId, dx: f64, dy: f64) {
        let Some(pile) = self.pile_mut(pid) else {
            return;
        };
        pile.frame = pile.frame.translated(dx, dy);
        let members = pile.members.clone();
        self.move_cards(&members, dx, dy);
    }

    /// Drops dragged cards with the pointer at world point `at`: onto a card
    /// makes a pile with it, onto a pile joins it; anywhere else the cards
    /// stay loose where they are (and leave a pile they were dragged out of).
    pub fn drop_cards(&mut self, ids: &[CardId], at: (f64, f64)) -> Dropped {
        if ids.is_empty() {
            return Dropped::Loose;
        }
        let target = match self.hit_excluding(at, ids) {
            Hit::Card(id) => match self.cards[id as usize].pile {
                Some(pid) => Some(Err(pid)),
                None => Some(Ok(id)),
            },
            Hit::Pile(pid) => Some(Err(pid)),
            Hit::Empty => None,
        };
        let result = match target {
            Some(Ok(target)) => {
                let pid = self.next_pile;
                self.next_pile += 1;
                let origin = self.cards[target as usize].rect;
                self.detach(ids);
                self.order.retain(|item| *item != Item::Card(target));
                self.piles.push(Pile::new(
                    pid,
                    Rect::new(
                        origin.x - super::layout::PILE_PAD,
                        origin.y - super::layout::PILE_HEAD_H - super::layout::PILE_PAD,
                        0.0,
                        0.0,
                    ),
                ));
                self.order.push(Item::Pile(pid));
                self.attach(pid, &[target]);
                self.attach(pid, ids);
                Dropped::NewPile(pid)
            }
            Some(Err(pid)) => {
                let moving: Vec<CardId> = ids
                    .iter()
                    .copied()
                    .filter(|&id| self.cards[id as usize].pile != Some(pid))
                    .collect();
                self.detach(&moving);
                self.attach(pid, &moving);
                self.raise_pile(pid);
                Dropped::JoinedPile(pid)
            }
            None => {
                let leaving: Vec<CardId> = ids
                    .iter()
                    .copied()
                    .filter(|&id| {
                        let card = &self.cards[id as usize];
                        card.pile
                            .and_then(|pid| self.pile(pid))
                            .is_some_and(|pile| {
                                !pile
                                    .frame
                                    .inflated(DETACH_MARGIN)
                                    .contains(card.rect.center())
                            })
                    })
                    .collect();
                self.detach(&leaving);
                for &id in &leaving {
                    self.order.push(Item::Card(id));
                }
                Dropped::Loose
            }
        };
        // Cards still in their pile snap back into its arrangement.
        let touched: Vec<PileId> = ids
            .iter()
            .filter_map(|&id| self.cards[id as usize].pile)
            .collect();
        for pid in touched {
            self.reflow(pid);
        }
        self.rerank();
        result
    }

    /// Takes cards out of their piles, dissolving piles left empty.
    fn detach(&mut self, ids: &[CardId]) {
        let mut emptied = Vec::new();
        for &id in ids {
            let Some(pid) = self.cards[id as usize].pile.take() else {
                if let Some(pos) = self.order.iter().position(|i| *i == Item::Card(id)) {
                    self.order.remove(pos);
                }
                continue;
            };
            if let Some(pile) = self.pile_mut(pid) {
                pile.members.retain(|&m| m != id);
                if pile.members.is_empty() {
                    emptied.push(pid);
                }
            }
            self.membership_changed(pid);
            self.reflow(pid);
            self.sync_grid(id);
        }
        self.piles.retain(|p| !emptied.contains(&p.id));
        self.order
            .retain(|item| !matches!(item, Item::Pile(pid) if emptied.contains(pid)));
    }

    fn attach(&mut self, pid: PileId, ids: &[CardId]) {
        let Some(pile) = self.pile_mut(pid) else {
            return;
        };
        pile.members.extend_from_slice(ids);
        for &id in ids {
            self.cards[id as usize].pile = Some(pid);
        }
        if !ids.is_empty() {
            self.membership_changed(pid);
        }
        self.reflow(pid);
    }

    /// Re-arranges a pile's members inside its frame.
    fn reflow(&mut self, pid: PileId) {
        let Some(pile) = self.pile(pid) else {
            return;
        };
        let origin = (pile.frame.x, pile.frame.y);
        let members = pile.members.clone();
        let sizes: Vec<_> = members
            .iter()
            .map(|&id| {
                let r = self.cards[id as usize].rect;
                (r.w, r.h)
            })
            .collect();
        let (mut frame, rects) = pile_layout(origin, &sizes);
        if pile.folded {
            frame = Rect::new(origin.0, origin.1, FOLDED_W, FOLDED_H);
        }
        for (&id, rect) in members.iter().zip(rects) {
            self.cards[id as usize].rect = rect;
        }
        if let Some(pile) = self.pile_mut(pid) {
            pile.frame = frame;
        }
        for id in members {
            self.sync_grid(id);
        }
    }

    /// Folds or unfolds a pile as one named layout step.
    pub fn set_folded(&mut self, pid: PileId, folded: bool) -> bool {
        if self.pile(pid).is_none_or(|pile| pile.folded == folded) {
            return false;
        }
        self.checkpoint_named(if folded { "Fold pile" } else { "Unfold pile" });
        if let Some(pile) = self.pile_mut(pid) {
            pile.folded = folded;
        }
        self.reflow(pid);
        if folded {
            let members = self
                .pile(pid)
                .map(|p| p.members.clone())
                .unwrap_or_default();
            self.selection.retain(|id| !members.contains(id));
            if self.focus.is_some_and(|id| members.contains(&id)) {
                self.focus = None;
                self.pile_focus = Some(pid);
            }
        }
        self.rerank();
        true
    }

    /// Sets a suggested label from a background scoring pass, only while
    /// the pile still holds exactly the scored cards, has no user title and
    /// was made by grouping. Not a layout step: it is no user change.
    pub fn set_suggestion(
        &mut self,
        pid: PileId,
        scored: &[CardId],
        label: Option<String>,
        confidence: f32,
    ) -> bool {
        let Some(pile) = self.pile_mut(pid) else {
            return false;
        };
        if !pile.auto || !pile.title.is_empty() || pile.members != scored {
            return false;
        }
        pile.suggested = label;
        pile.confidence = Some(confidence);
        true
    }

    /// Unnamed grouped piles still waiting for a label score, with their
    /// live cards.
    pub fn piles_needing_labels(&self) -> Vec<(PileId, Vec<CardId>)> {
        self.piles
            .iter()
            .filter(|pile| pile.auto && pile.title.is_empty() && pile.confidence.is_none())
            .filter(|pile| self.pile_has_live_cards(pile))
            .map(|pile| (pile.id, pile.members.clone()))
            .collect()
    }

    /// Live cards that are in no pile.
    pub fn loose_cards(&self) -> Vec<CardId> {
        self.live_cards()
            .filter(|&id| self.card(id).pile.is_none())
            .collect()
    }

    /// The layout to persist: every pile, and every card's place in
    /// drawing order (`z`), so piles' order and their cards' order return.
    pub fn saved_layout(&self) -> SavedLayout {
        let mut cards = Vec::with_capacity(self.cards.len());
        let mut piles = Vec::with_capacity(self.piles.len());
        let mut z = 0u32;
        for item in &self.order {
            match *item {
                Item::Card(id) => {
                    let rect = self.card(id).rect;
                    cards.push(SavedCard {
                        id,
                        at: (rect.x, rect.y),
                        pile: None,
                        z,
                    });
                    z += 1;
                }
                Item::Pile(pid) => {
                    let Some(pile) = self.pile(pid) else { continue };
                    piles.push(SavedPile {
                        id: pid,
                        title: pile.title.clone(),
                        auto: pile.auto,
                        suggested: pile.suggested.clone(),
                        confidence: pile.confidence,
                        folded: pile.folded,
                        frame: pile.frame,
                    });
                    for &id in &pile.members {
                        let rect = self.card(id).rect;
                        cards.push(SavedCard {
                            id,
                            at: (rect.x, rect.y),
                            pile: Some(pid),
                            z,
                        });
                        z += 1;
                    }
                }
            }
        }
        SavedLayout { piles, cards }
    }

    /// Puts back a persisted layout over this board's cards. Saved places
    /// always win; cards without one are taken off the board (not live)
    /// and returned, for the Arrived tray. History starts afresh.
    pub fn apply_saved(&mut self, saved: SavedLayout) -> Vec<CardId> {
        let mut cards = saved.cards;
        cards.retain(|c| (c.id as usize) < self.cards.len());
        cards.sort_by_key(|c| c.z);
        self.piles = saved
            .piles
            .iter()
            .map(|p| Pile {
                title: p.title.clone(),
                folded: p.folded,
                auto: p.auto,
                suggested: p.suggested.clone(),
                confidence: p.confidence,
                ..Pile::new(p.id, p.frame)
            })
            .collect();
        for card in &mut self.cards {
            card.pile = None;
        }
        let mut placed = vec![false; self.cards.len()];
        let mut order = Vec::new();
        for saved in &cards {
            if placed[saved.id as usize] {
                continue;
            }
            placed[saved.id as usize] = true;
            let card = &mut self.cards[saved.id as usize];
            card.rect = Rect::new(saved.at.0, saved.at.1, card.rect.w, card.rect.h);
            let pile = saved
                .pile
                .and_then(|pid| self.piles.iter_mut().find(|p| p.id == pid));
            match pile {
                Some(pile) => {
                    pile.members.push(saved.id);
                    self.cards[saved.id as usize].pile = Some(pile.id);
                    if !order.contains(&Item::Pile(pile.id)) {
                        order.push(Item::Pile(pile.id));
                    }
                }
                None => order.push(Item::Card(saved.id)),
            }
        }
        self.piles.retain(|p| !p.members.is_empty());
        let unplaced: Vec<CardId> = (0..self.cards.len() as CardId)
            .filter(|&id| !placed[id as usize])
            .collect();
        for &id in &unplaced {
            self.cards[id as usize].live = false;
            order.push(Item::Card(id));
        }
        self.order = order;
        self.next_pile = self.piles.iter().map(|p| p.id + 1).max().unwrap_or(1);
        let pids: Vec<_> = self.piles.iter().map(|p| p.id).collect();
        for pid in pids {
            self.reflow(pid);
        }
        self.reset_after_arrange();
        unplaced
    }

    /// Lays the board out afresh from first-open grouping: `planned` piles
    /// first, then the loose cards in `loose` order, in one grid. Every
    /// other card stays loose after them. History starts afresh.
    pub fn apply_plan(&mut self, planned: &[PlannedPile], loose: &[CardId]) {
        self.piles.clear();
        for card in &mut self.cards {
            card.pile = None;
        }
        let mut order = Vec::new();
        let mut used = vec![false; self.cards.len()];
        for plan in planned {
            let members: Vec<CardId> = plan
                .members
                .iter()
                .copied()
                .filter(|&id| {
                    (id as usize) < used.len() && !std::mem::replace(&mut used[id as usize], true)
                })
                .collect();
            if members.is_empty() {
                continue;
            }
            let pid = self.next_pile;
            self.next_pile += 1;
            for &id in &members {
                self.cards[id as usize].pile = Some(pid);
            }
            self.piles.push(Pile {
                members,
                title: plan.title.clone(),
                folded: plan.folded,
                auto: plan.auto,
                ..Pile::new(pid, Rect::default())
            });
            order.push(Item::Pile(pid));
        }
        let rest: Vec<CardId> = loose
            .iter()
            .copied()
            .chain(0..self.cards.len() as CardId)
            .filter(|&id| {
                (id as usize) < used.len() && !std::mem::replace(&mut used[id as usize], true)
            })
            .collect();
        order.extend(rest.into_iter().map(Item::Card));
        self.order = order;
        let pids: Vec<_> = self.piles.iter().map(|p| p.id).collect();
        for &pid in &pids {
            self.reflow(pid);
        }
        let sizes: Vec<_> = self
            .order
            .iter()
            .map(|&item| match item {
                Item::Card(id) => (self.card(id).rect.w, self.card(id).rect.h),
                Item::Pile(pid) => self
                    .pile(pid)
                    .map_or((0.0, 0.0), |p| (p.frame.w, p.frame.h)),
            })
            .collect();
        let rects = starting_grid(&sizes);
        for (item, rect) in self.order.clone().into_iter().zip(rects) {
            match item {
                Item::Card(id) => {
                    let card = &mut self.cards[id as usize];
                    card.rect = Rect::new(rect.x, rect.y, card.rect.w, card.rect.h);
                }
                Item::Pile(pid) => {
                    if let Some(pile) = self.pile_mut(pid) {
                        pile.frame.x = rect.x;
                        pile.frame.y = rect.y;
                    }
                    self.reflow(pid);
                }
            }
        }
        self.reset_after_arrange();
    }

    fn reset_after_arrange(&mut self) {
        for id in 0..self.cards.len() as CardId {
            self.sync_grid(id);
        }
        self.selection.clear();
        self.focus = None;
        self.pile_focus = None;
        self.undo.clear();
        self.redo.clear();
        self.rerank();
    }

    /// Auto-Group: makes a pile of each cluster's loose cards, beside the
    /// board, as one named layout step. Cards already in piles are never
    /// taken, so the user's piles stay exactly as they are.
    pub fn auto_group(&mut self, clusters: &[Vec<CardId>]) -> Vec<PileId> {
        let clusters: Vec<Vec<CardId>> = clusters
            .iter()
            .map(|cluster| {
                let mut seen = BTreeSet::new();
                cluster
                    .iter()
                    .copied()
                    .filter(|&id| {
                        (id as usize) < self.cards.len()
                            && self.is_live(id)
                            && self.card(id).pile.is_none()
                            && seen.insert(id)
                    })
                    .collect::<Vec<_>>()
            })
            .filter(|cluster| cluster.len() >= 2)
            .collect();
        if clusters.is_empty() {
            return Vec::new();
        }
        self.checkpoint_named("Auto-Group");
        let bounds = self.bounds();
        let sizes: Vec<(f64, f64)> = clusters
            .iter()
            .map(|cluster| {
                let members: Vec<_> = cluster
                    .iter()
                    .map(|&id| (self.card(id).rect.w, self.card(id).rect.h))
                    .collect();
                let (frame, _) = pile_layout((0.0, 0.0), &members);
                (frame.w, frame.h)
            })
            .collect();
        let width = sizes
            .iter()
            .map(|s| s.0)
            .fold(0.0, f64::max)
            .max(bounds.h.max(1200.0));
        let origin = (bounds.right() + GRID_GAP * 6.0, bounds.y);
        let spots = shelf_pack(&sizes, origin, width, GRID_GAP * 2.0);
        let mut made = Vec::new();
        for (cluster, spot) in clusters.iter().zip(spots) {
            let pid = self.next_pile;
            self.next_pile += 1;
            self.order
                .retain(|item| !matches!(item, Item::Card(id) if cluster.contains(id)));
            self.piles.push(Pile {
                auto: true,
                ..Pile::new(pid, Rect::new(spot.x, spot.y, 0.0, 0.0))
            });
            self.order.push(Item::Pile(pid));
            self.attach(pid, cluster);
            made.push(pid);
        }
        self.selection.clear();
        self.rerank();
        made
    }

    /// Wraps loose or piled cards into a new pile where the first one was.
    pub fn group(&mut self, ids: &[CardId]) -> Option<PileId> {
        if ids.len() < 2 {
            return None;
        }
        let first = ids[0];
        let rest: Vec<CardId> = ids[1..].to_vec();
        self.detach(&[first]);
        Some(match self.drop_onto_loose(first, &rest) {
            Dropped::NewPile(pid) => pid,
            _ => return None,
        })
    }

    /// The arrivals are already live and loose. Record just the layout
    /// change, so Undo leaves all of them on the table.
    pub fn place_arrived_as_pile(&mut self, ids: &[CardId]) -> Option<PileId> {
        if ids.len() < 2 {
            return None;
        }
        self.checkpoint_named("Place Arrived as Pile");
        self.group(ids)
    }

    fn drop_onto_loose(&mut self, target: CardId, ids: &[CardId]) -> Dropped {
        self.order.push(Item::Card(target));
        self.rerank();
        let at = self.cards[target as usize].rect.center();
        // Lift the target over everything so the drop lands on it.
        self.raise(&[target]);
        self.drop_cards(ids, at)
    }

    /// Dissolves a pile back into loose cards where they lie.
    pub fn explode(&mut self, pid: PileId) {
        let Some(pile) = self.pile(pid) else {
            return;
        };
        let members = pile.members.clone();
        let at = self.order.iter().position(|i| *i == Item::Pile(pid));
        for &id in &members {
            self.cards[id as usize].pile = None;
        }
        self.piles.retain(|p| p.id != pid);
        for &id in &members {
            self.sync_grid(id);
        }
        let loose = members.iter().map(|&id| Item::Card(id));
        match at {
            Some(pos) => {
                self.order.splice(pos..=pos, loose);
            }
            None => self.order.extend(loose),
        }
        self.rerank();
    }

    /// Packs the top-level items while keeping pile membership and order.
    pub fn tidy(&mut self) {
        let rect = |item: Item| match item {
            Item::Card(id) => self.card(id).live.then_some(self.card(id).rect),
            Item::Pile(pid) => self
                .pile(pid)
                .filter(|p| self.pile_has_live_cards(p))
                .map(|p| p.frame),
        };
        let items: Vec<_> = self
            .order
            .iter()
            .filter_map(|&item| rect(item).map(|r| (item, r)))
            .collect();
        if items.len() < 2 {
            return;
        }
        let origin = self.bounds();
        let sizes: Vec<_> = items.iter().map(|(_, r)| (r.w, r.h)).collect();
        self.checkpoint_named("Tidy");
        for ((item, old), new) in items.into_iter().zip(starting_grid(&sizes)) {
            let (dx, dy) = (new.x + origin.x - old.x, new.y + origin.y - old.y);
            match item {
                Item::Card(id) => self.move_cards(&[id], dx, dy),
                Item::Pile(pid) => self.move_pile(pid, dx, dy),
            }
        }
    }

    /// Offset to the closest aligned edge/centre with a nearby top-level item.
    pub fn snap(&mut self, moving: Rect, skip: &[CardId], threshold: f64) -> (f64, f64) {
        let area = moving.inflated(GRID_GAP + threshold);
        let mut items = Vec::new();
        self.visible(&area, &mut items);
        let mut x = None::<f64>;
        let mut y = None::<f64>;
        for item in items {
            let target = match item {
                Item::Card(id) if !skip.contains(&id) => self.card(id).rect,
                Item::Pile(pid) => match self.pile(pid) {
                    Some(pile) if !pile.members.iter().any(|id| skip.contains(id)) => pile.frame,
                    _ => continue,
                },
                _ => continue,
            };
            let (mx, my) = moving.center();
            let (tx, ty) = target.center();
            for (best, offsets) in [
                (
                    &mut x,
                    [
                        target.x - moving.x,
                        tx - mx,
                        target.right() - moving.right(),
                    ],
                ),
                (
                    &mut y,
                    [
                        target.y - moving.y,
                        ty - my,
                        target.bottom() - moving.bottom(),
                    ],
                ),
            ] {
                for delta in offsets {
                    if delta.abs() <= threshold && best.is_none_or(|old| delta.abs() < old.abs()) {
                        *best = Some(delta);
                    }
                }
            }
        }
        (x.unwrap_or_default(), y.unwrap_or_default())
    }

    /// Cards whose rectangles touch the lasso `area`.
    pub fn lasso(&mut self, area: &Rect) -> Vec<CardId> {
        self.cards_in(area)
    }

    /// The nearest card from `from` in `dir`: candidates lie within a 90°
    /// cone and are scored by distance along the direction plus 2.4 times
    /// the distance across it (canvas-design.md §7.4).
    pub fn neighbor(&self, from: CardId, dir: Direction) -> Option<CardId> {
        match self.keyboard_neighbor(Some(Item::Card(from)), (0.0, 0.0), dir, false)? {
            Item::Card(id) => Some(id),
            Item::Pile(_) => None,
        }
    }

    pub fn item_focus_rect(&self, item: Item) -> Option<Rect> {
        match item {
            Item::Card(id) => self.is_shown(id).then(|| self.card(id).rect),
            Item::Pile(id) => {
                let frame = self.pile(id)?.frame;
                Some(Rect::new(
                    frame.x,
                    frame.y,
                    frame.w,
                    super::layout::PILE_HEAD_H,
                ))
            }
        }
    }

    /// Arrows can move between cards and pile headers. When extending a
    /// card selection, only shown cards are candidates.
    pub fn keyboard_neighbor(
        &self,
        from: Option<Item>,
        center: (f64, f64),
        dir: Direction,
        include_piles: bool,
    ) -> Option<Item> {
        let origin = from.and_then(|item| self.item_focus_rect(item));
        let cards = self.live_cards().filter_map(|id| {
            let item = Item::Card(id);
            Some((item, self.item_focus_rect(item)?))
        });
        let piles = self
            .piles
            .iter()
            .filter(|pile| include_piles && self.pile_has_live_cards(pile))
            .filter_map(|pile| {
                let item = Item::Pile(pile.id);
                Some((item, self.item_focus_rect(item)?))
            });
        cards
            .chain(piles)
            .filter(|(item, _)| Some(*item) != from)
            .filter_map(|(item, rect)| {
                let (cx, cy) = rect.center();
                let Some(origin) = origin else {
                    return Some(((cx - center.0).hypot(cy - center.1), item));
                };
                let (ox, oy) = origin.center();
                let (dx, dy) = (cx - ox, cy - oy);
                // Along the perpendicular axis a pile header is a strip,
                // so Up can reach it from every card in the top row.
                let lateral = |a: f64, b: f64, origin_span: f64, target_span: f64| {
                    let span = match (from, item) {
                        (Some(Item::Pile(_)), Item::Pile(_)) => origin_span + target_span,
                        (Some(Item::Pile(_)), _) => origin_span,
                        (_, Item::Pile(_)) => target_span,
                        _ => 0.0,
                    };
                    ((a - b).abs() - span / 2.0).max(0.0)
                };
                let (along, across) = match dir {
                    Direction::Right => (dx, lateral(cy, oy, origin.h, rect.h)),
                    Direction::Left => (-dx, lateral(cy, oy, origin.h, rect.h)),
                    Direction::Down => (dy, lateral(cx, ox, origin.w, rect.w)),
                    Direction::Up => (-dy, lateral(cx, ox, origin.w, rect.w)),
                };
                (along > 1.0 && across <= along).then_some((along + 2.4 * across, item))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, item)| item)
    }

    /// The card nearest the world point `at`.
    pub fn nearest(&self, at: (f64, f64)) -> Option<CardId> {
        self.cards
            .iter()
            .enumerate()
            .filter(|&(id, _)| self.is_shown(id as CardId))
            .map(|(id, card)| {
                let (cx, cy) = card.rect.center();
                ((cx - at.0).powi(2) + (cy - at.1).powi(2), id as u32)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::layout::{FOLDED_H, FOLDED_W};

    fn board(n: usize) -> Board {
        Board::new(&vec![(3840, 2160); n])
    }

    #[test]
    fn dropping_a_card_on_a_card_makes_a_pile_that_moves_together() {
        let mut b = board(10);
        b.checkpoint();
        let target = b.card(5).rect.center();
        b.raise(&[0]);
        let r0 = b.card(0).rect;
        b.move_cards(&[0], target.0 - r0.center().0, target.1 - r0.center().1);
        let Dropped::NewPile(pid) = b.drop_cards(&[0], target) else {
            panic!("expected a new pile");
        };
        let pile = b.pile(pid).unwrap().clone();
        assert_eq!(pile.members, vec![5, 0]);
        assert_eq!(b.card(0).pile, Some(pid));
        for &m in &pile.members {
            assert!(pile.frame.contains(b.card(m).rect.center()));
        }
        let before: Vec<Rect> = pile.members.iter().map(|&m| b.card(m).rect).collect();
        b.move_pile(pid, 600.0, -40.0);
        for (&m, old) in pile.members.iter().zip(before) {
            assert_eq!(b.card(m).rect, old.translated(600.0, -40.0));
        }
        // The pile is hit by its cards and by its frame.
        assert_eq!(b.hit(b.card(5).rect.center()), Hit::Card(5));
        let header = b.pile(pid).unwrap().frame;
        assert_eq!(b.hit((header.x + 4.0, header.y + 4.0)), Hit::Pile(pid));
        assert!(b.undo().is_some());
        assert!(b.piles().is_empty());
        assert_eq!(b.card(0).pile, None);
        assert!(b.redo().is_some());
        assert_eq!(b.piles().len(), 1);
    }

    #[test]
    fn dropping_on_a_pile_joins_it_and_dragging_out_leaves_it() {
        let mut b = board(12);
        let pid = b.group(&[1, 2]).unwrap();
        let frame = b.pile(pid).unwrap().frame;
        let at = (frame.x + 5.0, frame.y + 5.0);
        assert_eq!(b.drop_cards(&[7, 8], at), Dropped::JoinedPile(pid));
        assert_eq!(b.pile(pid).unwrap().members, vec![1, 2, 7, 8]);
        // Drag card 2 far away and drop it on empty space.
        b.move_cards(&[2], 5000.0, 5000.0);
        let far = b.card(2).rect.center();
        assert_eq!(b.drop_cards(&[2], far), Dropped::Loose);
        assert_eq!(b.card(2).pile, None);
        assert_eq!(b.pile(pid).unwrap().members, vec![1, 7, 8]);
        // A small nudge inside the pile snaps back.
        let before = b.card(7).rect;
        b.move_cards(&[7], 3.0, 3.0);
        let inside = b.card(7).rect.center();
        let hit_target = b.drop_cards(&[7], (inside.0 + 1e6, inside.1));
        assert_eq!(hit_target, Dropped::Loose);
        assert_eq!(b.card(7).rect, before);
        // Emptying a pile dissolves it.
        b.explode(pid);
        assert!(b.piles().is_empty());
        assert!((0..12).all(|id| b.card(id).pile.is_none()));
    }

    #[test]
    fn tidy_and_snapping_use_named_layout_history() {
        let mut b = board(6);
        let pile = b.group(&[0, 1]).unwrap();
        b.move_pile(pile, 500.0, 500.0);
        let before = b.layout();
        b.tidy();
        let after = b.layout();
        assert!(before != after);
        let items: Vec<_> = b
            .order
            .iter()
            .map(|item| match *item {
                Item::Card(id) => b.card(id).rect,
                Item::Pile(id) => b.pile(id).unwrap().frame,
            })
            .collect();
        assert!(items
            .iter()
            .enumerate()
            .all(|(i, r)| { items[i + 1..].iter().all(|other| !r.intersects(other)) }));
        assert_eq!(b.undo().as_deref(), Some("Tidy"));
        assert!(b.layout() == before);
        assert_eq!(b.redo().as_deref(), Some("Tidy"));
        assert!(b.layout() == after);

        let mut b = board(2);
        let target = b.card(1).rect;
        let moving = target.translated(3.0, target.h + GRID_GAP);
        assert_eq!(b.snap(moving, &[0], 7.0), (-3.0, 0.0));
    }

    #[test]
    fn rename_updates_every_layout_and_trash_undo_restores_the_pile_slot() {
        let mut b = board(4);
        let old = PathBuf::from("original.png");
        let new = PathBuf::from("renamed.png");
        b.set_path(0, old.clone());
        b.checkpoint_named("Group 2 cards");
        let pile = b.group(&[0, 1]).unwrap();
        let home = b.card(0).rect;
        b.rename_path(&old, new.clone());
        assert_eq!(b.undo().as_deref(), Some("Group 2 cards"));
        assert_eq!(b.card(0).path, new);
        assert!(b.id_for(&old).is_none());
        assert_eq!(b.redo().as_deref(), Some("Group 2 cards"));
        assert_eq!(b.card(0).path, new);
        b.set_live(&new, false);
        assert_eq!(b.len(), 3);
        assert!(!b.cards_in(&home).contains(&0));
        assert!(b.pile(pile).unwrap().members.contains(&0));
        b.set_live(&new, true);
        assert_eq!(b.len(), 4);
        assert_eq!(b.card(0).pile, Some(pile));
        assert_eq!(b.card(0).rect, home);
        assert_eq!(b.pile(pile).unwrap().members, vec![0, 1]);
    }

    #[test]
    fn the_draw_list_is_bottom_to_top_and_only_what_is_visible() {
        let mut b = board(30);
        let all = b.bounds();
        let mut out = Vec::new();
        b.visible(&all, &mut out);
        assert_eq!(out.len(), 30);
        b.raise(&[0]);
        b.visible(&all, &mut out);
        assert_eq!(out.last(), Some(&Item::Card(0)));
        let first = b.card(3).rect;
        b.visible(&first.inflated(-1.0), &mut out);
        assert_eq!(out, vec![Item::Card(3)]);
        let pid = b.group(&[10, 11, 12]).unwrap();
        b.visible(&all.inflated(2000.0), &mut out);
        assert_eq!(out.len(), 28);
        assert!(out.contains(&Item::Pile(pid)));
    }

    #[test]
    fn lasso_and_arrow_focus_pick_the_expected_cards() {
        let mut b = board(25);
        let (a, c) = (b.card(0).rect, b.card(2).rect);
        let picked = b.lasso(&Rect::from_points(
            (a.x + 1.0, a.y + 1.0),
            (c.x + 1.0, c.y + 1.0),
        ));
        assert_eq!(picked, vec![0, 1, 2]);
        assert_eq!(b.neighbor(0, Direction::Right), Some(1));
        assert_eq!(b.neighbor(0, Direction::Left), None);
        let below = b.neighbor(0, Direction::Down).unwrap();
        assert!(b.card(below).rect.y > b.card(0).rect.bottom());
        assert_eq!(b.neighbor(below, Direction::Up), Some(0));
    }

    fn planned(members: &[CardId], auto: bool) -> PlannedPile {
        PlannedPile {
            members: members.to_vec(),
            title: String::new(),
            folded: false,
            auto,
        }
    }

    #[test]
    fn auto_group_takes_only_loose_cards_and_undoes_as_one_step() {
        let mut b = board(10);
        let user = b.group(&[0, 1]).unwrap();
        b.rename_pile(user, "Keepers".into());
        let kept = b.pile(user).unwrap().clone();
        let kept_rects: Vec<Rect> = kept.members.iter().map(|&id| b.card(id).rect).collect();
        let made = b.auto_group(&[vec![0, 2, 3], vec![4, 5], vec![6], vec![1, 7]]);
        assert_eq!(made.len(), 2);
        assert_eq!(b.pile(made[0]).unwrap().members, vec![2, 3]);
        assert_eq!(b.pile(made[1]).unwrap().members, vec![4, 5]);
        assert!(made.iter().all(|&pid| b.pile(pid).unwrap().auto));
        assert_eq!(b.pile(user), Some(&kept), "the user's pile is untouched");
        let rects: Vec<Rect> = kept.members.iter().map(|&id| b.card(id).rect).collect();
        assert_eq!(rects, kept_rects);
        assert_eq!(b.card(6).pile, None);
        for &pid in &made {
            let frame = b.pile(pid).unwrap().frame;
            assert!(!frame.intersects(&kept.frame));
            assert!(!frame.intersects(&b.card(8).rect));
        }
        assert_eq!(b.piles_needing_labels().len(), 2);
        assert_eq!(b.undo().as_deref(), Some("Auto-Group"));
        assert_eq!(b.piles(), std::slice::from_ref(&kept));
        assert!((2..10).all(|id| b.card(id).pile.is_none()));
        assert_eq!(b.redo().as_deref(), Some("Auto-Group"));
        assert_eq!(b.piles().len(), 3);
        // Nothing loose to group: no step at all.
        let mut c = board(2);
        c.group(&[0, 1]);
        let steps = c.can_undo();
        assert!(c.auto_group(&[vec![0, 1]]).is_empty());
        assert_eq!(c.can_undo(), steps);
    }

    #[test]
    fn a_folded_pile_hides_its_cards_takes_drops_and_unfolds_with_undo() {
        let mut b = board(8);
        let pid = b.group(&[0, 1, 2]).unwrap();
        let open = b.pile(pid).unwrap().frame;
        let inside = b.card(1).rect.center();
        assert!(b.set_folded(pid, true));
        assert!(!b.set_folded(pid, true));
        let chip = b.pile(pid).unwrap().frame;
        assert_eq!((chip.w, chip.h), (FOLDED_W, FOLDED_H));
        assert!(!b.is_shown(0) && b.is_live(0));
        assert_eq!(b.hit((chip.x + 20.0, chip.y + 60.0)), Hit::Pile(pid));
        assert!(b
            .lasso(&open)
            .iter()
            .all(|id| !b.pile(pid).unwrap().members.contains(id)));
        assert_ne!(b.hit(inside), Hit::Card(1));
        // Dropping a card on the chip joins the folded pile.
        b.checkpoint_named("Move 1 card");
        let at = (chip.x + 10.0, chip.y + 10.0);
        assert_eq!(b.drop_cards(&[5], at), Dropped::JoinedPile(pid));
        assert!(!b.is_shown(5));
        assert_eq!(b.pile(pid).unwrap().frame.w, FOLDED_W);
        assert_eq!(b.undo().as_deref(), Some("Move 1 card"));
        assert_eq!(b.undo().as_deref(), Some("Fold pile"));
        assert!(!b.pile(pid).unwrap().folded && b.is_shown(0));
        assert_eq!(b.pile(pid).unwrap().frame, open);
        assert_eq!(b.hit(inside), Hit::Card(1));
        // Exploding a folded pile brings every card back.
        b.redo();
        b.explode(pid);
        assert!((0..3).all(|id| b.is_shown(id)));
    }

    #[test]
    fn suggestions_clear_when_cards_change_and_never_cover_a_title() {
        let mut b = board(8);
        b.apply_plan(&[planned(&[0, 1, 2], true)], &[]);
        let pid = b.piles()[0].id;
        assert_eq!(b.piles_needing_labels(), vec![(pid, vec![0, 1, 2])]);
        assert!(b.set_suggestion(pid, &[0, 1, 2], Some("Mountain dawn".into()), 0.09));
        assert!(b.piles_needing_labels().is_empty());
        assert_eq!(
            b.pile(pid).unwrap().display_title().as_deref(),
            Some("~ Mountain dawn")
        );
        // Dragging a card out clears the label for rescoring.
        b.move_cards(&[2], 5000.0, 5000.0);
        let far = b.card(2).rect.center();
        assert_eq!(b.drop_cards(&[2], far), Dropped::Loose);
        assert_eq!(b.pile(pid).unwrap().suggested, None);
        assert_eq!(b.piles_needing_labels(), vec![(pid, vec![0, 1])]);
        // A score for the old cards is stale and refused.
        assert!(!b.set_suggestion(pid, &[0, 1, 2], Some("Neon street".into()), 0.2));
        assert!(b.set_suggestion(pid, &[0, 1], None, 0.01));
        assert_eq!(b.pile(pid).unwrap().display_title(), None);
        // The user's title always wins.
        b.rename_pile(pid, "Finalists".into());
        assert!(!b.set_suggestion(pid, &[0, 1], Some("Neon street".into()), 0.2));
        let frame = b.pile(pid).unwrap().frame;
        b.drop_cards(&[3], (frame.x + 4.0, frame.y + 4.0));
        assert_eq!(b.pile(pid).unwrap().title, "Finalists");
        assert!(b.piles_needing_labels().is_empty());
        assert_eq!(b.pile(pid).unwrap().bucket_name(), "Finalists");
        // A pile the user made never gets a label.
        let own = b.group(&[4, 5]).unwrap();
        assert!(!b.pile(own).unwrap().auto);
        assert!(!b.set_suggestion(own, &[4, 5], Some("Cars".into()), 0.3));
        assert_eq!(b.pile(own).unwrap().bucket_name(), "");
    }

    #[test]
    fn arrived_cards_are_placed_on_the_board_and_stay_put_through_undo() {
        let root = PathBuf::from("/work");
        let mut b = board(3);
        for id in 0..3 {
            b.set_path(id, root.join(format!("{id}.png")));
        }
        let mut saved = b.saved_layout();
        saved.cards.retain(|c| c.id != 2);
        let unplaced = b.apply_saved(saved);
        assert_eq!(unplaced, vec![2]);
        assert_eq!(b.len(), 2);
        b.checkpoint_named("Move 1 card");
        b.move_cards(&[0], 30.0, 0.0);
        b.place(2, (900.0, 40.0));
        let new = b.add_card(root.join("3.png"), (1920, 1080), (1200.0, 40.0));
        assert_eq!(b.len(), 4);
        assert!(b.is_shown(2) && b.is_shown(new));
        assert_eq!(b.hit(b.card(2).rect.center()), Hit::Card(2));
        assert_eq!(b.id_for(&root.join("3.png")), Some(new));
        assert_eq!(b.undo().as_deref(), Some("Move 1 card"));
        assert_eq!((b.card(2).rect.x, b.card(2).rect.y), (900.0, 40.0));
        assert_eq!((b.card(new).rect.x, b.card(new).rect.y), (1200.0, 40.0));
        assert_eq!(b.len(), 4);
    }

    #[test]
    fn place_arrived_as_pile_undo_and_redo_keep_restored_and_new_cards() {
        let mut b = board(3);
        let restored_path = PathBuf::from("/work/restored.png");
        b.set_path(2, restored_path.clone());
        let mut saved = b.saved_layout();
        saved.cards.retain(|card| card.id != 2);
        assert_eq!(b.apply_saved(saved), vec![2]);
        b.place(2, (100.0, 400.0));
        let new = b.add_card("/work/new.png".into(), (1920, 1080), (400.0, 400.0));
        let before = b.saved_layout();
        let pile = b.place_arrived_as_pile(&[2, new]).unwrap();
        assert_eq!(b.pile(pile).unwrap().members, [2, new]);
        let after = b.saved_layout();
        assert_eq!(b.undo().as_deref(), Some("Place Arrived as Pile"));
        assert_eq!(b.saved_layout(), before);
        assert!(b.is_live(2) && b.is_live(new));
        assert!(!b.can_undo());
        assert_eq!(b.redo().as_deref(), Some("Place Arrived as Pile"));
        assert_eq!(b.saved_layout(), after);
    }

    #[test]
    fn undo_keeps_a_bounded_history() {
        let mut b = board(3);
        for i in 0..150 {
            b.checkpoint();
            b.move_cards(&[0], 1.0 + f64::from(i), 0.0);
        }
        let mut steps = 0;
        while b.undo().is_some() {
            steps += 1;
        }
        assert_eq!(steps, UNDO_DEPTH);
    }

    #[test]
    fn a_held_off_edit_comes_back_inside_its_parents_pile() {
        let mut b = board(6);
        let pid = b.group(&[1, 2]).unwrap();
        // Card 4 is a file the saved layout did not know: held off.
        b.set_path(4, PathBuf::from("/w/cropped/a.png"));
        b.set_live(Path::new("/w/cropped/a.png"), false);
        assert!(!b.is_live(4));
        b.place_beside(4, 2);
        assert!(b.is_live(4));
        assert_eq!(b.card(4).pile, Some(pid));
        assert_eq!(b.pile(pid).unwrap().members, vec![1, 2, 4]);
        assert!(b.pile(pid).unwrap().frame.contains(b.card(4).rect.center()));
        assert!(!b.order.contains(&Item::Card(4)));
        // Beside a loose parent it stays loose, next to it.
        b.set_path(5, PathBuf::from("/w/cropped/b.png"));
        b.set_live(Path::new("/w/cropped/b.png"), false);
        b.place_beside(5, 0);
        assert!(b.is_live(5));
        assert_eq!(b.card(5).pile, None);
        assert!(b.card(5).rect.x > b.card(0).rect.x);
    }

}
