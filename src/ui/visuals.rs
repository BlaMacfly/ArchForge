//! Icônes et modèles 3D du client ArchLord dans l'interface : chargement en arrière-plan (les paquets du
//! client sont lus à la demande), textures egui gardées en cache, et visionneuse 3D dessinée par egui
//! (triangles projetés et triés du plus loin au plus proche : pas de GPU à configurer, aucune dépendance de
//! rendu en plus).

use egui::{Color32, Pos2, Rect, Sense, TextureHandle, TextureId, Ui};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::common::{error, muted};
use crate::assets::{Assets, Image, Model};
use crate::codex::Visual;
use crate::task::Task;

fn to_texture(ctx: &egui::Context, name: &str, img: &Image, repeat: bool) -> TextureHandle {
    let image = egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba);
    let options = if repeat { egui::TextureOptions::LINEAR_REPEAT } else { egui::TextureOptions::LINEAR };
    ctx.load_texture(name, image, options)
}

enum IconSlot {
    Loading(Task<Option<Image>>),
    Ready(Option<TextureHandle>),
}

/// Accès aux assets du client et cache des icônes.
#[derive(Default)]
pub struct Visuals {
    assets: Option<Arc<Assets>>,
    /// Pourquoi le client n'est pas utilisable (dossier absent ou incorrect).
    pub problem: Option<String>,
    icons: HashMap<String, IconSlot>,
}

impl Visuals {
    pub fn new(game: Option<PathBuf>) -> Self {
        let mut v = Visuals::default();
        v.set_game(game);
        v
    }

    pub fn set_game(&mut self, game: Option<PathBuf>) {
        self.icons.clear();
        self.assets = None;
        self.problem = None;
        match game {
            None => self.problem = Some("Dossier du client ArchLord non choisi : icônes et modèles 3D indisponibles.".into()),
            Some(dir) => match Assets::open(dir) {
                Ok(a) => self.assets = Some(Arc::new(a)),
                Err(e) => self.problem = Some(format!("{e:#}")),
            },
        }
    }

    pub fn game_dir(&self) -> Option<PathBuf> {
        self.assets.as_ref().map(|a| a.game_dir().to_path_buf())
    }

    pub fn assets(&self) -> Option<Arc<Assets>> {
        self.assets.clone()
    }

    fn icon(&mut self, ctx: &egui::Context, key: String, load: impl FnOnce(&Assets) -> anyhow::Result<Option<Image>> + Send + 'static) -> Option<TextureHandle> {
        let assets = self.assets.clone()?;
        let slot = self.icons.entry(key.clone()).or_insert_with(|| IconSlot::Loading(Task::spawn(ctx, move || load(&assets))));
        if let IconSlot::Loading(task) = slot {
            let result = task.poll()?;
            *slot = IconSlot::Ready(result.ok().flatten().map(|img| to_texture(ctx, &key, &img, false)));
        }
        match slot {
            IconSlot::Ready(t) => t.clone(),
            IconSlot::Loading(_) => None,
        }
    }

    /// Icône d'un objet (None tant qu'elle se charge, ou si le client n'en a pas).
    pub fn item_icon(&mut self, ctx: &egui::Context, tid: i64) -> Option<TextureHandle> {
        self.icon(ctx, format!("item:{tid}"), move |a| a.item_icon(tid))
    }

    pub fn skill_icon(&mut self, ctx: &egui::Context, name: &str) -> Option<TextureHandle> {
        let name = name.to_string();
        self.icon(ctx, format!("skill:{}", name.to_ascii_lowercase()), move |a| a.skill_icon(&name))
    }
}

/// Petite icône (carrée) ou un emplacement vide de même taille, pour garder l'alignement.
pub fn icon_or_space(ui: &mut Ui, icon: Option<&TextureHandle>, size: f32) {
    match icon {
        Some(t) => {
            ui.add(egui::Image::new(t).fit_to_exact_size(egui::vec2(size, size)).corner_radius(3.0));
        }
        None => {
            ui.allocate_exact_size(egui::vec2(size, size), Sense::hover());
        }
    }
}

// ------------------------------------------------------------------ visionneuse 3D

struct Loaded {
    model: Model,
    textures: HashMap<String, TextureHandle>,
    center: [f32; 3],
    radius: f32,
}

/// Visionneuse d'un modèle : glisser pour tourner, molette pour zoomer, double-clic pour revenir à la vue
/// de départ.
pub struct ModelView {
    task: Option<Task<Option<Model>>>,
    loaded: Option<Loaded>,
    missing: bool,
    error: Option<String>,
    yaw: f32,
    pitch: f32,
    zoom: f32,
}

impl ModelView {
    pub fn new(ctx: &egui::Context, assets: &Arc<Assets>, visual: Visual) -> Self {
        let a = assets.clone();
        let task = Task::spawn(ctx, move || match visual {
            Visual::CreatureModel { tid, dff, armour } => a.creature_model(tid, dff, Some(armour)),
            Visual::ItemModel(tid) => a.item_model(tid),
            _ => Ok(None),
        });
        ModelView { task: Some(task), loaded: None, missing: false, error: None, yaw: 0.0, pitch: -0.15, zoom: 1.0 }
    }

    pub fn is_model(v: &Visual) -> bool {
        matches!(v, Visual::CreatureModel { .. } | Visual::ItemModel(_))
    }

    /// Rien à montrer (le client n'a pas de modèle pour cette entrée).
    pub fn missing(&self) -> bool {
        self.missing
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(task) = &self.task else { return };
        let Some(result) = task.poll() else { return };
        self.task = None;
        match result {
            Ok(Some(model)) => {
                let textures = model.textures.iter().map(|(name, img)| (name.clone(), to_texture(ctx, &format!("model:{name}"), img, true))).collect();
                let (center, radius) = model.bounds();
                self.loaded = Some(Loaded { model, textures, center, radius });
            }
            Ok(None) => self.missing = true,
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    pub fn show(&mut self, ui: &mut Ui, size: egui::Vec2) {
        self.poll(ui.ctx());
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8.0, Color32::from_rgb(22, 22, 26));
        painter.rect_stroke(rect, 8.0, egui::Stroke::new(1.0, Color32::from_rgb(52, 52, 59)), egui::StrokeKind::Inside);
        let Some(loaded) = &self.loaded else {
            let text = if let Some(e) = &self.error {
                error(e)
            } else if self.missing {
                muted("Pas de modèle dans le client")
            } else {
                muted("Chargement du modèle…")
            };
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, text.text(), egui::FontId::proportional(13.0), if self.error.is_some() { super::common::ERR } else { super::common::MUTED });
            return;
        };
        if resp.dragged() {
            let d = resp.drag_delta();
            self.yaw += d.x * 0.012;
            self.pitch = (self.pitch + d.y * 0.012).clamp(-1.5, 1.5);
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                self.zoom = (self.zoom * (scroll * 0.003).exp()).clamp(0.3, 8.0);
            }
        }
        if resp.double_clicked() {
            (self.yaw, self.pitch, self.zoom) = (0.0, -0.15, 1.0);
        }
        paint_model(&painter, rect.shrink(8.0), loaded, self.yaw, self.pitch, self.zoom);
        let files = &loaded.model.files;
        let info = match files.len() {
            0 | 1 => format!("{} · {} triangles", files.join(""), loaded.model.triangle_count()),
            n => format!("{} + {} · {} triangles", files[0], n - 1, loaded.model.triangle_count()),
        };
        painter.text(rect.left_bottom() + egui::vec2(8.0, -6.0), egui::Align2::LEFT_BOTTOM, info, egui::FontId::proportional(11.0), super::common::MUTED);
        resp.on_hover_text(format!("Glisser pour tourner, molette pour zoomer, double-clic pour revenir à la vue de départ.\nFichiers du client : {}", files.join(", ")));
    }
}

/// Dessin du modèle : rotation (lacet puis tangage), projection orthographique, triangles triés du plus
/// loin au plus proche (algorithme du peintre), éclairage diffus simple par sommet.
fn paint_model(painter: &egui::Painter, rect: Rect, loaded: &Loaded, yaw: f32, pitch: f32, zoom: f32) {
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let c = loaded.center;
    let rotate = |p: [f32; 3]| -> [f32; 3] {
        let (x, y, z) = (p[0], p[1], p[2]);
        // Lacet autour de Y.
        let (x, z) = (x * cy + z * sy, -x * sy + z * cy);
        // Tangage autour de X.
        let (y, z) = (y * cp - z * sp, y * sp + z * cp);
        [x, y, z]
    };
    let scale = rect.width().min(rect.height()) / (2.0 * loaded.radius) * zoom;
    let origin = rect.center();
    let light = {
        let l = [0.35f32, 0.55, 0.75];
        let n = (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt();
        [l[0] / n, l[1] / n, l[2] / n]
    };

    struct Projected {
        pos: Vec<Pos2>,
        depth: Vec<f32>,
        shade: Vec<f32>,
    }
    let projected: Vec<Projected> = loaded
        .model
        .parts
        .iter()
        .map(|part| {
            let mut pos = Vec::with_capacity(part.positions.len());
            let mut depth = Vec::with_capacity(part.positions.len());
            for p in &part.positions {
                let r = rotate([p[0] - c[0], p[1] - c[1], p[2] - c[2]]);
                pos.push(Pos2::new(origin.x + r[0] * scale, origin.y - r[1] * scale));
                depth.push(r[2]);
            }
            let shade = part
                .normals
                .iter()
                .map(|n| {
                    let r = rotate(*n);
                    0.45 + 0.6 * (r[0] * light[0] + r[1] * light[1] + r[2] * light[2]).abs()
                })
                .collect();
            Projected { pos, depth, shade }
        })
        .collect();

    // (profondeur, partie, premier indice) de chaque triangle.
    let mut tris: Vec<(f32, u32, u32)> = Vec::new();
    for (pi, part) in loaded.model.parts.iter().enumerate() {
        let d = &projected[pi].depth;
        for (ti, t) in part.indices.chunks_exact(3).enumerate() {
            let z = d[t[0] as usize] + d[t[1] as usize] + d[t[2] as usize];
            tris.push((z, pi as u32, (ti * 3) as u32));
        }
    }
    // Le plus loin d'abord : la caméra regarde vers −Z, une profondeur plus grande est plus proche.
    tris.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut mesh = egui::Mesh::default();
    let mut current: Option<TextureId> = None;
    for (_, pi, start) in tris {
        let part = &loaded.model.parts[pi as usize];
        let texture = part.texture.as_ref().and_then(|n| loaded.textures.get(n)).map(|t| t.id());
        let tex_id = texture.unwrap_or_default();
        if current != Some(tex_id) {
            if !mesh.is_empty() {
                painter.add(egui::Shape::mesh(std::mem::take(&mut mesh)));
            }
            mesh = egui::Mesh::with_texture(tex_id);
            current = Some(tex_id);
        }
        let pr = &projected[pi as usize];
        let base = mesh.vertices.len() as u32;
        for k in 0..3 {
            let i = part.indices[(start + k) as usize] as usize;
            let s = pr.shade.get(i).copied().unwrap_or(1.0).min(1.0);
            let col = part.color;
            let color = Color32::from_rgba_unmultiplied(
                (col[0] as f32 * s) as u8,
                (col[1] as f32 * s) as u8,
                (col[2] as f32 * s) as u8,
                col[3],
            );
            let uv = if texture.is_some() { Pos2::new(part.uvs[i][0], part.uvs[i][1]) } else { egui::epaint::WHITE_UV };
            mesh.vertices.push(egui::epaint::Vertex { pos: pr.pos[i], uv, color });
        }
        mesh.indices.extend_from_slice(&[base, base + 1, base + 2]);
    }
    if !mesh.is_empty() {
        painter.add(egui::Shape::mesh(mesh));
    }
}

#[cfg(test)]
mod tests {
    //! Visionneuse sans fenêtre : un modèle d'un triangle, glissé à la souris puis zoomé.
    use super::*;
    use crate::assets::Part;
    use egui_kittest::Harness;

    fn triangle() -> ModelView {
        let model = Model {
            parts: vec![Part {
                positions: vec![[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 2.0, 0.0]],
                normals: vec![[0.0, 0.0, 1.0]; 3],
                uvs: vec![[0.0, 0.0]; 3],
                indices: vec![0, 1, 2],
                texture: None,
                color: [200, 180, 160, 255],
            }],
            ..Default::default()
        };
        let (center, radius) = model.bounds();
        ModelView {
            task: None,
            loaded: Some(Loaded { model, textures: HashMap::new(), center, radius }),
            missing: false,
            error: None,
            yaw: 0.0,
            pitch: -0.15,
            zoom: 1.0,
        }
    }

    #[test]
    fn glisser_tourne_le_modele() {
        let mut harness = Harness::builder().with_size(egui::vec2(400.0, 400.0)).with_accessibility_check(false).build_ui_state(
            |ui, view: &mut ModelView| {
                // Comme dans la fiche : la visionneuse est dans une zone qui défile.
                egui::ScrollArea::vertical().show(ui, |ui| view.show(ui, egui::vec2(300.0, 300.0)));
            },
            triangle(),
        );
        harness.run();
        let start = egui::pos2(150.0, 150.0);
        harness.hover_at(start);
        harness.run();
        harness.drag_at(start);
        harness.run();
        for i in 1..=10 {
            harness.hover_at(start + egui::vec2(10.0 * i as f32, 4.0 * i as f32));
            harness.run();
        }
        harness.drop_at(start + egui::vec2(100.0, 40.0));
        harness.run();
        let v = harness.state();
        assert!(v.yaw > 0.5, "lacet après le glisser : {}", v.yaw);
        assert!(v.pitch > 0.0, "tangage après le glisser : {}", v.pitch);
    }
}
