//! Attribution-preserving etymology, cognate, and descendant tree walks over [`Pack`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use crate::error::PackError;
use crate::model::{
    ArchivedDescendantNode, ArchivedEtymologyLink, EntryRef, EtymologyLink, EtymologyRelation,
    ReviewRecord, ReviewStatus, SourceRef, StringId,
};
use crate::pack::{EtymologyView, Pack, RedirectLookupError, deserialize_archived};

/// Hard maximum traversal depth for [`Pack::walk_etymology`].
pub const MAX_ETYMOLOGY_WALK_DEPTH: u8 = 16;

/// Hard maximum number of visited entry nodes returned by [`Pack::walk_etymology`].
pub const MAX_ETYMOLOGY_WALK_NODES: usize = 256;

/// Hard maximum total descendant reflex nodes expanded across one [`Pack::walk_etymology`].
pub const MAX_ETYMOLOGY_WALK_DESCENDANTS: usize = 256;

/// Hard maximum descendant reflex nodes expanded for a single [`EtymologyStep`] in [`Pack::walk_etymology`].
pub const MAX_STEP_DESCENDANTS: usize = 64;

/// Hard maximum nesting depth permitted when reconstructing a descendant reflex tree.
pub const MAX_DESCENDANT_TREE_DEPTH: usize = 64;

/// Resolved source attribution attached to an etymology link or descendant reflex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedSource {
    /// Fact imported from English Wiktionary.
    Wiktionary {
        /// Wiktionary page title.
        page: String,
        /// Canonical Wiktionary page URL.
        url: String,
        /// Wiktionary dump date (`YYYY-MM-DD`).
        dump_date: String,
    },
    /// Fact cited from a scholarly work listed in `works.yaml`.
    Work {
        /// Work key resolved from `STRINGS`.
        work: String,
        /// Page or section locator inside the work.
        locator: String,
    },
    /// Fact attested in an inscription from the corpus.
    Inscription {
        /// Inscription identifier resolved from `STRINGS`.
        inscription: String,
    },
}

/// Resolved review metadata attached to an etymology link or descendant reflex.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedReview {
    /// Review status (`Imported`, `Reviewed`, or `Verified`).
    pub status: ReviewStatus,
    /// Optional reviewer identifier resolved from `STRINGS`.
    pub by: Option<String>,
    /// Optional ISO-8601 review date.
    pub date: Option<String>,
}

/// Etymology link with resolved language, source, and review strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEtymologyLink {
    /// Etymological relationship kind.
    pub relation: EtymologyRelation,
    /// Source/cognate language tag.
    pub lang: String,
    /// Linked term text (`None` for bare or descriptive uncertainty markers).
    pub term: Option<String>,
    /// Optional gloss of the linked term.
    pub gloss: Option<String>,
    /// Target Wurda entry ID when present in the pack.
    pub target_id: Option<String>,
    /// Resolved source attribution.
    pub source: ResolvedSource,
    /// Resolved review attribution.
    pub review: ResolvedReview,
}

/// Nested descendant reflex node with resolved language, source, and review attribution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDescendant {
    /// Daughter language code.
    pub lang: String,
    /// Reflex term in the daughter language.
    pub term: String,
    /// Target Wurda entry ID when present in the pack.
    pub target_id: Option<String>,
    /// Whether this reflex derivation is marked uncertain.
    pub uncertain: bool,
    /// Resolved source attribution.
    pub source: ResolvedSource,
    /// Resolved review attribution.
    pub review: ResolvedReview,
    /// Nested child reflexes derived from this reflex.
    pub children: Vec<ResolvedDescendant>,
}

/// Single visited entry node inside an [`EtymologyWalk`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtymologyStep {
    /// Lightweight summary of this visited entry.
    pub entry: EntryRef,
    /// BFS hop depth from the walk root (`0` for the root entry).
    pub depth: u8,
    /// Relation of the link that reached this step (`None` at depth `0`).
    pub via_relation: Option<EtymologyRelation>,
    /// Optional prose etymology summary on this entry.
    pub text: Option<String>,
    /// Outgoing etymology links with resolved attribution.
    pub links: Vec<ResolvedEtymologyLink>,
    /// Shared nested descendant tree of this entry with resolved attribution.
    pub descendants: Arc<[ResolvedDescendant]>,
}

/// Bounded, cycle-safe etymology, cognate, and descendant walk rooted at one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EtymologyWalk {
    /// Root entry summary (after resolving redirects).
    pub root: EntryRef,
    /// Visited entries in deterministic BFS order starting at `root`.
    pub steps: Vec<EtymologyStep>,
    /// All cognate links encountered across the walked steps with full attribution.
    pub cognates: Vec<ResolvedEtymologyLink>,
    /// Shared nested descendant reflex tree of `root` with full attribution.
    pub descendants: Arc<[ResolvedDescendant]>,
    /// `true` if `max_depth`, `MAX_ETYMOLOGY_WALK_NODES`, or `MAX_ETYMOLOGY_WALK_DESCENDANTS`
    /// stopped traversal or descendant expansion early.
    pub truncated: bool,
    /// `true` if an actual cycle on the active traversal path (or a cyclic ID redirect)
    /// was encountered and skipped.
    pub cycle_detected: bool,
}

impl Pack {
    /// Resolves a [`SourceRef`] into human-readable strings from `STRINGS`.
    pub fn resolve_source(&self, src: &SourceRef) -> Result<ResolvedSource, PackError> {
        Ok(match src {
            SourceRef::Wiktionary(w) => ResolvedSource::Wiktionary {
                page: w.page.clone(),
                url: w.url.clone(),
                dump_date: w.dump_date.clone(),
            },
            SourceRef::Work(w) => {
                let work = self
                    .string(w.work)
                    .ok_or_else(|| {
                        PackError::Archive("work source string ID out of range".to_owned())
                    })?
                    .to_owned();
                ResolvedSource::Work {
                    work,
                    locator: w.locator.clone(),
                }
            }
            SourceRef::Inscription(i) => {
                let inscription = self
                    .string(i.inscription)
                    .ok_or_else(|| {
                        PackError::Archive("inscription source string ID out of range".to_owned())
                    })?
                    .to_owned();
                ResolvedSource::Inscription { inscription }
            }
        })
    }

    /// Resolves a [`ReviewRecord`] into human-readable strings from `STRINGS`.
    pub fn resolve_review(&self, rev: &ReviewRecord) -> Result<ResolvedReview, PackError> {
        let by = rev
            .by
            .map(|id| {
                self.string(id)
                    .map(ToOwned::to_owned)
                    .ok_or_else(|| PackError::Archive("reviewer string ID out of range".to_owned()))
            })
            .transpose()?;
        Ok(ResolvedReview {
            status: rev.status,
            by,
            date: rev.date.clone(),
        })
    }

    /// Walks etymology links, cognates, and descendant trees starting at `id`.
    ///
    /// Follows ID redirects cleanly, runs 3-color DFS cycle detection across the visited
    /// subgraph so cross-branch cycles set `cycle_detected = true` without misclassifying DAG
    /// diamonds, bounds depth to `max_depth.min(MAX_ETYMOLOGY_WALK_DEPTH)`, visited entries to
    /// [`MAX_ETYMOLOGY_WALK_NODES`], per-step descendants to [`MAX_STEP_DESCENDANTS`], and total
    /// expanded descendants to [`MAX_ETYMOLOGY_WALK_DESCENDANTS`].
    pub fn walk_etymology(&self, id: &str, max_depth: u8) -> Result<EtymologyWalk, PackError> {
        let root_idx = self.resolve_lookup_index(id)?;
        let effective_max_depth = max_depth.min(MAX_ETYMOLOGY_WALK_DEPTH);

        let mut enqueued: BTreeSet<u32> = BTreeSet::new();
        enqueued.insert(root_idx);
        let mut queue: VecDeque<(u32, u8, Option<EtymologyRelation>)> = VecDeque::new();
        queue.push_back((root_idx, 0, None));

        let mut steps = Vec::new();
        let mut edges: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        let mut cognates = Vec::new();
        type CognateKey = (String, Option<String>, Option<String>, Option<String>);
        let mut seen_cognates: BTreeSet<CognateKey> = BTreeSet::new();
        let mut remaining_descendants = MAX_ETYMOLOGY_WALK_DESCENDANTS;
        let mut truncated = false;
        let mut cycle_detected = false;

        while let Some((entry_idx, depth, via_relation)) = queue.pop_front() {
            if steps.len() >= MAX_ETYMOLOGY_WALK_NODES {
                truncated = true;
                break;
            }
            let entry_view = self.entry_by_index(entry_idx).ok_or_else(|| {
                PackError::Archive("missing entry during etymology walk".to_owned())
            })?;
            let entry_ref = entry_view.to_ref();
            let etym_view = self.etymology_by_index(entry_idx).ok_or_else(|| {
                PackError::Archive("missing etymology section during walk".to_owned())
            })?;
            let archived_etym = etym_view.archived();
            let text = archived_etym.text.as_ref().map(|s| s.as_str().to_owned());
            let links = self.resolve_archived_links(archived_etym.links.as_slice())?;
            let mut step_budget = remaining_descendants.min(MAX_STEP_DESCENDANTS);
            let before_step = step_budget;
            let (descendants_vec, desc_truncated) = self.build_archived_descendants_tree_bounded(
                archived_etym.descendants.as_slice(),
                &mut step_budget,
            )?;
            remaining_descendants -= before_step - step_budget;
            if desc_truncated {
                truncated = true;
            }
            let descendants: Arc<[ResolvedDescendant]> = Arc::from(descendants_vec);

            let out_targets = edges.entry(entry_idx).or_default();
            for link in &links {
                if link.relation == EtymologyRelation::Cognate {
                    let dedup_key = (
                        link.lang.clone(),
                        link.term.clone(),
                        link.target_id.clone(),
                        link.gloss.clone(),
                    );
                    if seen_cognates.insert(dedup_key) {
                        cognates.push(link.clone());
                    }
                }
                if let Some(target_id) = &link.target_id {
                    match self.resolve_lookup_outcome(target_id) {
                        Ok(target_idx) => {
                            out_targets.push(target_idx);
                            if !enqueued.contains(&target_idx) {
                                if depth < effective_max_depth {
                                    if enqueued.len() >= MAX_ETYMOLOGY_WALK_NODES {
                                        truncated = true;
                                    } else {
                                        enqueued.insert(target_idx);
                                        queue.push_back((
                                            target_idx,
                                            depth + 1,
                                            Some(link.relation),
                                        ));
                                    }
                                } else {
                                    truncated = true;
                                }
                            }
                        }
                        Err(RedirectLookupError::NotFound | RedirectLookupError::Retired) => {}
                        Err(RedirectLookupError::Cycle(_) | RedirectLookupError::DepthExceeded) => {
                            cycle_detected = true;
                        }
                    }
                }
            }

            steps.push(EtymologyStep {
                entry: entry_ref,
                depth,
                via_relation,
                text,
                links,
                descendants,
            });
        }

        if !cycle_detected && has_directed_cycle(root_idx, &edges) {
            cycle_detected = true;
        }

        let root = steps
            .first()
            .map(|s| s.entry.clone())
            .ok_or_else(|| PackError::Archive("etymology walk produced no root step".to_owned()))?;
        let descendants = steps
            .first()
            .map(|s| Arc::clone(&s.descendants))
            .unwrap_or_else(|| Arc::from([]));

        Ok(EtymologyWalk {
            root,
            steps,
            cognates,
            descendants,
            truncated,
            cycle_detected,
        })
    }

    pub(crate) fn resolve_archived_links(
        &self,
        raw_links: &[ArchivedEtymologyLink],
    ) -> Result<Vec<ResolvedEtymologyLink>, PackError> {
        let mut out = Vec::with_capacity(raw_links.len());
        for raw in raw_links {
            let link = deserialize_archived::<EtymologyLink>(raw)?;
            let lang = self
                .string(link.lang)
                .ok_or_else(|| {
                    PackError::Archive("etymology link lang string ID invalid".to_owned())
                })?
                .to_owned();
            out.push(ResolvedEtymologyLink {
                relation: link.relation,
                lang,
                term: link.term,
                gloss: link.gloss,
                target_id: link.target_id,
                source: self.resolve_source(&link.source)?,
                review: self.resolve_review(&link.review)?,
            });
        }
        Ok(out)
    }

    pub(crate) fn build_archived_descendants_tree_bounded(
        &self,
        flat: &[ArchivedDescendantNode],
        remaining_budget: &mut usize,
    ) -> Result<(Vec<ResolvedDescendant>, bool), PackError> {
        if flat.is_empty() {
            return Ok((Vec::new(), false));
        }
        if *remaining_budget == 0 {
            return Ok((Vec::new(), true));
        }

        let take = flat.len().min(*remaining_budget);
        let was_truncated = take < flat.len();
        *remaining_budget -= take;

        let slice = &flat[..take];
        let mut nodes: Vec<Option<ResolvedDescendant>> = Vec::with_capacity(take);
        let mut depths: Vec<usize> = Vec::with_capacity(take);

        for (idx, item) in slice.iter().enumerate() {
            let parent_idx = item.parent_index.as_ref().map(|p| p.to_native());
            let depth = if let Some(p_idx) = parent_idx {
                if (p_idx as usize) >= idx {
                    return Err(PackError::Archive(
                        "descendant node parent_index must precede child index".to_owned(),
                    ));
                }
                let d = depths[p_idx as usize] + 1;
                if d >= MAX_DESCENDANT_TREE_DEPTH {
                    return Err(PackError::Archive(format!(
                        "descendant tree depth {d} exceeds maximum of {MAX_DESCENDANT_TREE_DEPTH}"
                    )));
                }
                d
            } else {
                0
            };
            depths.push(depth);

            let lang_id = StringId(item.lang.0.to_native());
            let lang = self
                .string(lang_id)
                .ok_or_else(|| PackError::Archive("descendant lang string ID invalid".to_owned()))?
                .to_owned();
            let src = deserialize_archived::<SourceRef>(&item.source)?;
            let rev = deserialize_archived::<ReviewRecord>(&item.review)?;

            nodes.push(Some(ResolvedDescendant {
                lang,
                term: item.term.as_str().to_owned(),
                target_id: item.target_id.as_ref().map(|s| s.as_str().to_owned()),
                uncertain: item.uncertain,
                source: self.resolve_source(&src)?,
                review: self.resolve_review(&rev)?,
                children: Vec::new(),
            }));
        }

        // Attach children bottom-up so every child attaches after its own descendants.
        let mut roots = Vec::new();
        for idx in (0..take).rev() {
            let node = nodes[idx]
                .take()
                .ok_or_else(|| PackError::Archive("duplicate descendant take".to_owned()))?;
            if let Some(p_idx) = slice[idx].parent_index.as_ref().map(|p| p.to_native()) {
                let parent = nodes
                    .get_mut(p_idx as usize)
                    .and_then(Option::as_mut)
                    .ok_or_else(|| {
                        PackError::Archive("missing descendant parent node".to_owned())
                    })?;
                parent.children.push(node);
            } else {
                roots.push(node);
            }
        }

        // Reverse root and child lists iteratively (bottom-up attachment pushed in reverse).
        roots.reverse();
        let mut stack: Vec<&mut ResolvedDescendant> = roots.iter_mut().collect();
        while let Some(node) = stack.pop() {
            node.children.reverse();
            for child in &mut node.children {
                stack.push(child);
            }
        }

        Ok((roots, was_truncated))
    }
}

impl<'a> EtymologyView<'a> {
    /// Returns outgoing etymology links with resolved language, source, and review strings.
    pub fn resolved_links(&self) -> Result<Vec<ResolvedEtymologyLink>, PackError> {
        self.pack()
            .resolve_archived_links(self.archived().links.as_slice())
    }

    /// Reconstructs up to [`MAX_ETYMOLOGY_WALK_DESCENDANTS`] nested descendant reflex nodes
    /// with resolved source and review strings. Use [`EtymologyView::descendants_tree_bounded`]
    /// to detect truncation or specify a custom node cap.
    pub fn descendants_tree(&self) -> Result<Vec<ResolvedDescendant>, PackError> {
        let (roots, _) = self.descendants_tree_bounded(MAX_ETYMOLOGY_WALK_DESCENDANTS)?;
        Ok(roots)
    }

    /// Reconstructs nested descendant reflex nodes up to `max_nodes`, returning `(tree, truncated)`.
    pub fn descendants_tree_bounded(
        &self,
        max_nodes: usize,
    ) -> Result<(Vec<ResolvedDescendant>, bool), PackError> {
        let mut budget = max_nodes;
        self.pack().build_archived_descendants_tree_bounded(
            self.archived().descendants.as_slice(),
            &mut budget,
        )
    }
}

fn has_directed_cycle(root: u32, edges: &BTreeMap<u32, Vec<u32>>) -> bool {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Color {
        Gray,
        Black,
    }

    let mut colors: BTreeMap<u32, Color> = BTreeMap::new();
    let mut stack: Vec<(u32, usize)> = vec![(root, 0)];
    colors.insert(root, Color::Gray);

    while let Some((node, next_idx)) = stack.pop() {
        let neighbors = edges.get(&node).map(Vec::as_slice).unwrap_or(&[]);
        if next_idx < neighbors.len() {
            stack.push((node, next_idx + 1));
            let target = neighbors[next_idx];
            match colors.get(&target) {
                Some(Color::Gray) => return true,
                Some(Color::Black) => {}
                None => {
                    if edges.contains_key(&target) {
                        colors.insert(target, Color::Gray);
                        stack.push((target, 0));
                    } else {
                        colors.insert(target, Color::Black);
                    }
                }
            }
        } else {
            colors.insert(node, Color::Black);
        }
    }
    false
}
