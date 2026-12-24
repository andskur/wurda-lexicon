//! Attribution-preserving etymology, cognate, and shared-DAG descendant walks over [`Pack`].

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use crate::error::PackError;
use crate::model::{
    EntryRef, EtymNodeId, EtymologyLink, EtymologyRelation, ReviewId, ReviewRecord, ReviewStatus,
    SourceId, SourceRef,
};
use crate::pack::{EtymologyView, Pack, RedirectLookupError};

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
    /// Optional Latin-script spelling preserved verbatim from Wiktionary's `roman` field.
    ///
    /// Never fabricated or transliterated at runtime. For example, Wiktionary writes
    /// Proto-Norse `*ᚺᛚᛖᚹᚨᛉ` as `*hlewaʀ`, whereas Wurda's own transliteration uses `z`.
    pub roman: Option<String>,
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
        Ok(match *src {
            SourceRef::Wiktionary(w) => ResolvedSource::Wiktionary {
                page: self.string_result(w.page)?,
                url: self.string_result(w.url)?,
                dump_date: self.string_result(w.dump_date)?,
            },
            SourceRef::Work(w) => ResolvedSource::Work {
                work: self.string_result(w.work)?,
                locator: self.string_result(w.locator)?,
            },
            SourceRef::Inscription(i) => ResolvedSource::Inscription {
                inscription: self.string_result(i.inscription)?,
            },
        })
    }

    /// Resolves a [`SourceId`] through `SOURCES` and `STRINGS`.
    pub fn resolve_source_id(&self, id: SourceId) -> Result<ResolvedSource, PackError> {
        let src = self.source(id)?;
        self.resolve_source(&src)
    }

    /// Resolves a [`ReviewRecord`] into human-readable strings from `STRINGS`.
    pub fn resolve_review(&self, rev: &ReviewRecord) -> Result<ResolvedReview, PackError> {
        let by = rev.by.map(|id| self.string_result(id)).transpose()?;
        let date = rev.date.map(|id| self.string_result(id)).transpose()?;
        Ok(ResolvedReview {
            status: rev.status,
            by,
            date,
        })
    }

    /// Resolves a [`ReviewId`] through `REVIEWS` and `STRINGS`.
    pub fn resolve_review_id(&self, id: ReviewId) -> Result<ResolvedReview, PackError> {
        let rev = self.review(id)?;
        self.resolve_review(&rev)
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
            let entry_view = self.entry_by_index_result(entry_idx)?;
            let entry_ref = entry_view.to_ref();
            let etym_view = self.etymology_by_index_result(entry_idx)?;
            let etym = etym_view.etymology();
            let text = etym.text.map(|sid| self.string_result(sid)).transpose()?;
            let links = self.resolve_links(&etym.links)?;
            let mut step_budget = remaining_descendants.min(MAX_STEP_DESCENDANTS);
            let before_step = step_budget;
            let (descendants_vec, desc_truncated) = if etym.root_nodes.is_empty() {
                (Vec::new(), false)
            } else {
                let inherited_source = *entry_view.record().sources.first().ok_or_else(|| {
                    PackError::Archive("entry missing required sources[0]".to_owned())
                })?;
                self.build_descendants_tree_bounded(
                    &etym.root_nodes,
                    inherited_source,
                    &mut step_budget,
                )?
            };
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

    pub(crate) fn resolve_links(
        &self,
        raw_links: &[EtymologyLink],
    ) -> Result<Vec<ResolvedEtymologyLink>, PackError> {
        let mut out = Vec::with_capacity(raw_links.len());
        for link in raw_links {
            out.push(ResolvedEtymologyLink {
                relation: link.relation,
                lang: self.string_result(link.lang)?,
                term: link.term.map(|s| self.string_result(s)).transpose()?,
                gloss: link.gloss.map(|s| self.string_result(s)).transpose()?,
                target_id: link.target_id.map(|s| self.string_result(s)).transpose()?,
                source: self.resolve_source_id(link.source)?,
                review: self.resolve_review_id(link.review)?,
            });
        }
        Ok(out)
    }

    /// Expands `root_nodes` from the hash-consed `ETYM_NODES` DAG in exact pre-order DFS,
    /// inheriting `inherited_source` whenever a node has `own_source == None`.
    pub(crate) fn build_descendants_tree_bounded(
        &self,
        root_nodes: &[EtymNodeId],
        inherited_source: SourceId,
        remaining_budget: &mut usize,
    ) -> Result<(Vec<ResolvedDescendant>, bool), PackError> {
        if root_nodes.is_empty() {
            return Ok((Vec::new(), false));
        }
        if *remaining_budget == 0 {
            return Ok((Vec::new(), true));
        }

        struct CachedDescNode {
            lang: String,
            term: String,
            roman: Option<String>,
            target_id: Option<String>,
            uncertain: bool,
            source: ResolvedSource,
            review: ResolvedReview,
            children: Vec<EtymNodeId>,
        }

        let mut source_cache: HashMap<SourceId, ResolvedSource> = HashMap::new();
        source_cache.insert(inherited_source, self.resolve_source_id(inherited_source)?);
        let mut review_cache: HashMap<ReviewId, ResolvedReview> = HashMap::new();
        let mut node_cache: HashMap<EtymNodeId, CachedDescNode> = HashMap::new();

        // Pre-order DFS frame: `(node_id, parent_slot_in_flat, depth)`.
        let mut stack: Vec<(EtymNodeId, Option<usize>, usize)> =
            Vec::with_capacity(root_nodes.len());
        for &nid in root_nodes.iter().rev() {
            stack.push((nid, None, 0));
        }

        let mut flat: Vec<(Option<usize>, ResolvedDescendant)> = Vec::new();
        let mut was_truncated = false;

        while let Some((node_id, parent_slot, depth)) = stack.pop() {
            if *remaining_budget == 0 {
                was_truncated = true;
                break;
            }
            if depth >= MAX_DESCENDANT_TREE_DEPTH {
                return Err(PackError::Archive(format!(
                    "descendant tree depth {depth} exceeds maximum of {MAX_DESCENDANT_TREE_DEPTH}"
                )));
            }
            *remaining_budget -= 1;

            let cached = match node_cache.entry(node_id) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let node = self.etym_node(node_id)?;
                    let src_id = node.own_source.unwrap_or(inherited_source);
                    let source = match source_cache.get(&src_id) {
                        Some(s) => s.clone(),
                        None => {
                            let s = self.resolve_source_id(src_id)?;
                            source_cache.insert(src_id, s.clone());
                            s
                        }
                    };
                    let review = match review_cache.get(&node.review) {
                        Some(r) => r.clone(),
                        None => {
                            let r = self.resolve_review_id(node.review)?;
                            review_cache.insert(node.review, r.clone());
                            r
                        }
                    };
                    e.insert(CachedDescNode {
                        lang: self.string_result(node.lang)?,
                        term: self.string_result(node.term)?,
                        roman: self
                            .descendant_roman(node_id)
                            .map(|sid| self.string_result(sid))
                            .transpose()?,
                        target_id: node.target_id.map(|s| self.string_result(s)).transpose()?,
                        uncertain: node.uncertain,
                        source,
                        review,
                        children: node.children,
                    })
                }
            };

            let my_slot = flat.len();
            flat.push((
                parent_slot,
                ResolvedDescendant {
                    lang: cached.lang.clone(),
                    term: cached.term.clone(),
                    roman: cached.roman.clone(),
                    target_id: cached.target_id.clone(),
                    uncertain: cached.uncertain,
                    source: cached.source.clone(),
                    review: cached.review.clone(),
                    children: Vec::new(),
                },
            ));

            for &child in cached.children.iter().rev() {
                stack.push((child, Some(my_slot), depth + 1));
            }
        }

        // Attach children bottom-up in reverse slot order, then reverse child lists once.
        let mut nodes: Vec<Option<ResolvedDescendant>> = flat
            .iter_mut()
            .map(|(_, n)| Some(std::mem::replace(n, empty_desc())))
            .collect();
        let mut roots = Vec::new();
        for idx in (0..flat.len()).rev() {
            let Some(node) = nodes[idx].take() else {
                return Err(PackError::Archive("duplicate descendant take".to_owned()));
            };
            if let Some(p_idx) = flat[idx].0 {
                let parent = nodes
                    .get_mut(p_idx)
                    .and_then(Option::as_mut)
                    .ok_or_else(|| {
                        PackError::Archive("missing descendant parent node".to_owned())
                    })?;
                parent.children.push(node);
            } else {
                roots.push(node);
            }
        }

        roots.reverse();
        let mut rev_stack: Vec<&mut ResolvedDescendant> = roots.iter_mut().collect();
        while let Some(node) = rev_stack.pop() {
            node.children.reverse();
            for child in &mut node.children {
                rev_stack.push(child);
            }
        }

        Ok((roots, was_truncated))
    }
}

fn empty_desc() -> ResolvedDescendant {
    ResolvedDescendant {
        lang: String::new(),
        term: String::new(),
        roman: None,
        target_id: None,
        uncertain: false,
        source: ResolvedSource::Inscription {
            inscription: String::new(),
        },
        review: ResolvedReview {
            status: ReviewStatus::Imported,
            by: None,
            date: None,
        },
        children: Vec::new(),
    }
}

impl EtymologyView {
    /// Returns outgoing etymology links with resolved language, source, and review strings.
    pub fn resolved_links(&self) -> Result<Vec<ResolvedEtymologyLink>, PackError> {
        self.pack.resolve_links(&self.etym.links)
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
        if self.etym.root_nodes.is_empty() {
            return Ok((Vec::new(), false));
        }
        if max_nodes == 0 {
            return Ok((Vec::new(), true));
        }
        let entry_rec = self.pack.entry_record_by_index_result(self.entry_index)?;
        let inherited_source = *entry_rec
            .sources
            .first()
            .ok_or_else(|| PackError::Archive("entry missing required sources[0]".to_owned()))?;
        let mut budget = max_nodes;
        self.pack.build_descendants_tree_bounded(
            &self.etym.root_nodes,
            inherited_source,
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
