//! Écran « Répertoire » : recherche sur tout le jeu et fiches croisées en lecture seule (voir `codex.rs`),
//! avec les icônes et modèles 3D du client.

use egui::{Color32, RichText, Sense, Ui};
use serde_json::Value;
use std::sync::Arc;

use super::common::{card, error, muted, ACCENT_LIGHT, MUTED};
use super::visuals::{icon_or_space, ModelView, Visuals};
use crate::codex::{self, Cell, Fiche, Hit, Kind, Link, Visual};
use crate::db::Db;
use crate::editor::display;
use crate::task::Slot;

const LIMIT: usize = 60;

pub enum CodexAction {
    /// Ouvrir l'entrée dans son éditeur.
    Edit { route: &'static str, id: Value },
    /// Choisir le dossier du client.
    ChooseClient,
}

pub struct CodexView {
    term: String,
    kinds: Vec<Kind>,
    hits: Vec<Hit>,
    searched: Option<(String, Vec<Kind>)>,
    search: Slot<Vec<Hit>>,
    search_error: Option<String>,
    fiche: Option<Fiche>,
    loading: Slot<Fiche>,
    fiche_error: Option<String>,
    history: Vec<Link>,
    pos: usize,
    model: Option<ModelView>,
}

impl Default for CodexView {
    fn default() -> Self {
        CodexView {
            term: String::new(),
            kinds: Vec::new(),
            hits: Vec::new(),
            searched: None,
            search: Slot::default(),
            search_error: None,
            fiche: None,
            loading: Slot::default(),
            fiche_error: None,
            history: Vec::new(),
            pos: 0,
            model: None,
        }
    }
}

impl CodexView {
    /// Ouvre une fiche (en l'ajoutant à l'historique).
    pub fn open(&mut self, ctx: &egui::Context, db: &Arc<Db>, link: Link) {
        if self.history.get(self.pos) != Some(&link) {
            self.history.truncate(self.pos + 1);
            self.history.push(link.clone());
            self.pos = self.history.len() - 1;
        }
        self.load(ctx, db, link);
    }

    fn load(&mut self, ctx: &egui::Context, db: &Arc<Db>, link: Link) {
        let db = db.clone();
        self.fiche_error = None;
        self.loading.start(ctx, move || codex::fiche(&db, link.kind, &link.id));
    }

    fn kinds(&self) -> Vec<Kind> {
        if self.kinds.is_empty() { Kind::ALL.to_vec() } else { self.kinds.clone() }
    }

    pub fn show(&mut self, ui: &mut Ui, db: &Arc<Db>, visuals: &mut Visuals) -> Option<CodexAction> {
        let ctx = ui.ctx().clone();
        let mut action = None;

        // Résultats arrivés.
        if let Some(r) = self.search.poll() {
            match r {
                Ok(h) => {
                    self.hits = h;
                    self.search_error = None;
                }
                Err(e) => self.search_error = Some(format!("{e:#}")),
            }
        }
        if let Some(r) = self.loading.poll() {
            match r {
                Ok(f) => {
                    self.model = None;
                    if let Some(assets) = visuals.assets() {
                        if let Some(v) = f.visuals.iter().find(|v| ModelView::is_model(v)) {
                            self.model = Some(ModelView::new(&ctx, &assets, v.clone()));
                        }
                    }
                    self.fiche = Some(f);
                }
                Err(e) => self.fiche_error = Some(format!("{e:#}")),
            }
        }
        // Nouvelle recherche quand le texte ou les sortes changent.
        let wanted = (self.term.trim().to_string(), self.kinds());
        if self.searched.as_ref() != Some(&wanted) && !self.search.busy() {
            let (term, kinds) = wanted.clone();
            let db = db.clone();
            self.search.start(&ctx, move || codex::search(&db, &term, &kinds, LIMIT));
            self.searched = Some(wanted);
        }

        ui.horizontal(|ui| {
            ui.heading(RichText::new("Répertoire").strong());
            ui.label(muted("tout le jeu, en lecture seule : objets, créatures, PNJ, quêtes, compétences, titres, régions, téléportation, objets du monde"));
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.term).hint_text("Nom ou identifiant…").desired_width(320.0));
            if self.search.busy() {
                ui.spinner();
            }
            ui.add_space(8.0);
            for kind in Kind::ALL {
                let on = self.kinds.contains(&kind);
                if ui.add(egui::Button::selectable(on, kind.plural())).clicked() {
                    if on {
                        self.kinds.retain(|k| *k != kind);
                    } else {
                        self.kinds.push(kind);
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            match (&visuals.problem, visuals.game_dir()) {
                (Some(p), _) => {
                    ui.label(RichText::new(p).color(super::common::WARN).small());
                }
                (None, Some(dir)) => {
                    ui.label(muted(format!("Client : {}", dir.display())).small());
                }
                _ => {}
            }
            if ui.small_button("Dossier du client…").clicked() {
                action = Some(CodexAction::ChooseClient);
            }
        });
        ui.separator();

        let mut open: Option<Link> = None;
        let height = ui.available_height();
        ui.horizontal_top(|ui| {
            // Résultats.
            ui.allocate_ui_with_layout(egui::vec2(340.0, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                if let Some(e) = &self.search_error {
                    ui.label(error(e));
                }
                ui.label(muted(match self.hits.len() {
                    0 => "Aucun résultat".to_string(),
                    n if n >= LIMIT => format!("{n} résultats ({LIMIT} au plus par sorte : précise la recherche)"),
                    n => format!("{n} résultat(s)"),
                }).small());
                egui::ScrollArea::vertical().id_salt("codex-hits").auto_shrink(false).show(ui, |ui| {
                    let current = self.history.get(self.pos).cloned();
                    for hit in &self.hits {
                        let link = Link { kind: hit.kind, id: hit.id.clone() };
                        let selected = current.as_ref() == Some(&link);
                        let icon = match hit.kind {
                            Kind::Item => hit.id.as_i64().and_then(|t| visuals.item_icon(&ctx, t)),
                            _ => None,
                        };
                        let resp = ui
                            .horizontal(|ui| {
                                icon_or_space(ui, icon.as_ref(), 28.0);
                                ui.vertical(|ui| {
                                    let name = if hit.name.is_empty() { format!("#{}", display(&hit.id)) } else { hit.name.clone() };
                                    ui.label(RichText::new(name).color(if selected { ACCENT_LIGHT } else { Color32::WHITE }));
                                    let mut sub = format!("{} · {}", hit.kind.label(), display(&hit.id));
                                    if !hit.detail.is_empty() {
                                        sub.push_str(" · ");
                                        sub.push_str(&hit.detail);
                                    }
                                    ui.label(muted(sub).small());
                                });
                            })
                            .response
                            .interact(Sense::click());
                        if resp.hovered() {
                            ui.painter().rect_filled(resp.rect, 4.0, Color32::from_white_alpha(8));
                        }
                        if resp.clicked() {
                            open = Some(link);
                        }
                        ui.add_space(2.0);
                    }
                });
            });
            ui.separator();
            // Fiche.
            ui.vertical(|ui| {
                egui::ScrollArea::vertical().id_salt("codex-fiche").auto_shrink(false).show(ui, |ui| {
                    if let Some(a) = self.fiche_ui(ui, visuals, &mut open) {
                        action = Some(a);
                    }
                });
            });
        });
        if let Some(link) = open {
            self.open(&ctx, db, link);
        }
        action
    }

    fn fiche_ui(&mut self, ui: &mut Ui, visuals: &mut Visuals, open: &mut Option<Link>) -> Option<CodexAction> {
        let ctx = ui.ctx().clone();
        let mut action = None;
        // Précédent / suivant.
        ui.horizontal(|ui| {
            if ui.add_enabled(self.pos > 0 && !self.history.is_empty(), egui::Button::new("‹ Précédent")).clicked() {
                self.pos -= 1;
                *open = Some(self.history[self.pos].clone());
            }
            if ui.add_enabled(self.pos + 1 < self.history.len(), egui::Button::new("Suivant ›")).clicked() {
                self.pos += 1;
                *open = Some(self.history[self.pos].clone());
            }
            if self.loading.busy() {
                ui.spinner();
            }
        });
        if let Some(e) = &self.fiche_error {
            ui.label(error(e));
        }
        let Some(fiche) = &self.fiche else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| ui.label(muted("Choisis une entrée à gauche pour voir sa fiche.")));
            return None;
        };

        ui.add_space(4.0);
        ui.horizontal_top(|ui| {
            // Icône.
            let icon = fiche.visuals.iter().find_map(|v| match v {
                Visual::ItemIcon(t) => visuals.item_icon(&ctx, *t),
                Visual::SkillIcon(n) => visuals.skill_icon(&ctx, n),
                _ => None,
            });
            if let Some(t) = icon {
                ui.add(egui::Image::new(&t).fit_to_exact_size(egui::vec2(56.0, 56.0)).corner_radius(6.0));
            }
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.heading(RichText::new(&fiche.title).strong());
                    ui.label(muted(format!("{} {}", fiche.kind.label(), display(&fiche.id))));
                });
                if !fiche.subtitle.is_empty() {
                    ui.label(RichText::new(&fiche.subtitle).color(ACCENT_LIGHT));
                }
                ui.horizontal(|ui| {
                    if let Some(route) = fiche.kind.editor_route() {
                        if ui.button("Modifier dans l'éditeur").clicked() {
                            action = Some(CodexAction::Edit { route, id: fiche.id.clone() });
                        }
                    }
                    if ui.button("Copier l'ID").clicked() {
                        ui.ctx().copy_text(display(&fiche.id));
                    }
                });
            });
        });
        ui.add_space(6.0);

        // Faits, et modèle 3D à droite.
        let has_model = self.model.as_ref().is_some_and(|m| !m.missing());
        ui.horizontal_top(|ui| {
            let facts_width = if has_model { (ui.available_width() - 360.0).max(260.0) } else { ui.available_width() };
            ui.allocate_ui_with_layout(egui::vec2(facts_width, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                card(ui, |ui| {
                    egui::Grid::new("codex-facts").num_columns(2).spacing([16.0, 6.0]).striped(false).show(ui, |ui| {
                        for (label, cell) in &fiche.facts {
                            ui.label(muted(label));
                            cell_ui(ui, &ctx, visuals, cell, open);
                            ui.end_row();
                        }
                    });
                });
            });
            if let Some(m) = &mut self.model {
                if !m.missing() {
                    m.show(ui, egui::vec2(340.0, 340.0));
                }
            }
        });

        // Carte des positions.
        if !fiche.points.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new(format!("Positions ({})", fiche.points.len())).strong());
            map_ui(ui, &fiche.points);
        }

        // Sections.
        for (si, sec) in fiche.sections.iter().enumerate() {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(&sec.title).strong().size(15.0));
                ui.label(muted(format!("({})", sec.rows.len())));
            });
            if !sec.note.is_empty() {
                ui.label(muted(&sec.note).small());
            }
            if sec.rows.is_empty() {
                ui.label(muted("—"));
                continue;
            }
            egui::Grid::new(("codex-section", si)).striped(true).spacing([18.0, 4.0]).min_col_width(40.0).show(ui, |ui| {
                for c in &sec.columns {
                    ui.label(RichText::new(c).color(MUTED).small());
                }
                ui.end_row();
                for row in sec.rows.iter().take(300) {
                    for cell in row {
                        cell_ui(ui, &ctx, visuals, cell, open);
                    }
                    ui.end_row();
                }
            });
            if sec.rows.len() > 300 {
                ui.label(muted(format!("… et {} autres lignes", sec.rows.len() - 300)).small());
            }
        }
        action
    }
}

/// Une case : texte ou lien vers une autre fiche (avec l'icône de l'objet visé).
fn cell_ui(ui: &mut Ui, ctx: &egui::Context, visuals: &mut Visuals, cell: &Cell, open: &mut Option<Link>) {
    match &cell.link {
        Some(link) => {
            ui.horizontal(|ui| {
                if link.kind == Kind::Item {
                    if let Some(t) = link.id.as_i64().and_then(|tid| visuals.item_icon(ctx, tid)) {
                        ui.add(egui::Image::new(&t).fit_to_exact_size(egui::vec2(18.0, 18.0)).corner_radius(2.0));
                    }
                }
                let text = if cell.text.is_empty() { format!("{} {}", link.kind.label(), display(&link.id)) } else { cell.text.clone() };
                if ui.link(RichText::new(text).color(ACCENT_LIGHT)).on_hover_text(format!("{} {}", link.kind.label(), display(&link.id))).clicked() {
                    *open = Some(link.clone());
                }
            });
        }
        None => {
            ui.label(&cell.text);
        }
    }
}

/// Positions sur un plan (X vers la droite, Z vers le bas), cadré sur les points.
fn map_ui(ui: &mut Ui, points: &[codex::Point]) {
    let width = ui.available_width().min(700.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 220.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 8.0, Color32::from_rgb(22, 22, 26));
    let (mut x0, mut x1, mut z0, mut z1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for p in points {
        x0 = x0.min(p.x);
        x1 = x1.max(p.x);
        z0 = z0.min(p.z);
        z1 = z1.max(p.z);
    }
    // Au moins 4000 unités de côté, pour qu'un point isolé ne remplisse pas tout.
    let span = (x1 - x0).max(z1 - z0).max(4000.0) * 1.15;
    let (cx, cz) = ((x0 + x1) / 2.0, (z0 + z1) / 2.0);
    let inner = rect.shrink(14.0);
    let scale = (inner.width().min(inner.height()) as f64) / span;
    let to_screen = |x: f64, z: f64| egui::pos2(inner.center().x + ((x - cx) * scale) as f32, inner.center().y + ((z - cz) * scale) as f32);
    let hover = resp.hover_pos();
    let mut tip: Option<&codex::Point> = None;
    for p in points {
        let s = to_screen(p.x, p.z);
        painter.circle_filled(s, 3.5, super::common::ACCENT);
        if hover.is_some_and(|h| h.distance(s) < 7.0) {
            tip = Some(p);
        }
    }
    painter.text(rect.left_bottom() + egui::vec2(8.0, -6.0), egui::Align2::LEFT_BOTTOM, format!("X {:.0} … {:.0}   Z {:.0} … {:.0}", x0, x1, z0, z1), egui::FontId::proportional(11.0), MUTED);
    if let Some(p) = tip {
        resp.on_hover_text(format!("{}\nX {:.0}  Z {:.0}", p.label, p.x, p.z));
    }
}
