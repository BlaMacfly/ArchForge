//! Assets du client ArchLord : icônes des objets et des compétences, modèles 3D des créatures et des
//! objets, lus au lancement dans le dossier `Game` du client de l'utilisateur (ArchForge n'en distribue
//! aucun). Les formats viennent d'ArchRust (`crates/archrust-data`, `crates/archrust-crypto`) ; la logique
//! d'ouverture suit celle de son moteur (`archrust-engine/src/assets.rs`) :
//!
//! - un dossier qui contient `Reference.Dat` et `Data.Dat` est un paquet (index chiffré en AES-GCM) ;
//! - une entrée absente est cherchée dans le paquet de surcharge `etc` (`dossier\fichier`) ;
//! - textures `.tx1` : dictionnaire RenderWare chiffré en RC4 (MD5 de « asdfqwer ») ;
//! - tables `ini\*.ini` : RC4 (MD5 de « 1111 ») ;
//! - modèles `.ecl` : clumps RenderWare 3.7, nommés par leur numéro en hexadécimal.

use anyhow::{anyhow, Context, Result};
use archrust_crypto::{capi_crypt, decrypt_overlay_entry, KEY_TEXTURE};
use archrust_data::ini::IniTable;
use archrust_data::pack::PackIndex;
use archrust_data::rw::{Clump, TextureDictionary};
use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// Image RGBA (non prémultipliée).
#[derive(Clone, Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Une partie d'un modèle : triangles d'un même matériau, déjà placés dans le repère du modèle.
#[derive(Clone, Debug)]
pub struct Part {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub texture: Option<String>,
    pub color: [u8; 4],
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub parts: Vec<Part>,
    /// Textures des parties, décodées, par nom de matériau.
    pub textures: HashMap<String, Image>,
    /// Fichiers lus (`a0000248.ecl`…), pour l'affichage.
    pub files: Vec<String>,
}

impl Model {
    pub fn triangle_count(&self) -> usize {
        self.parts.iter().map(|p| p.indices.len() / 3).sum()
    }

    /// Centre et rayon de la boîte englobante.
    pub fn bounds(&self) -> ([f32; 3], f32) {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in self.parts.iter().flat_map(|p| &p.positions) {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        if lo[0] > hi[0] {
            return ([0.0; 3], 1.0);
        }
        let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
        let r = ((hi[0] - lo[0]).powi(2) + (hi[1] - lo[1]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt() / 2.0;
        (c, r.max(1e-3))
    }
}

struct Pack {
    index: PackIndex,
    data: Mutex<File>,
}

/// Paquet de surcharge (racine `packed_client`).
const OVERLAY_DIR: &str = "etc";

/// Dossiers de recherche des textures des modèles, dans l'ordre d'Archonia.exe (sans les variantes de
/// qualité : le dossier de base suffit).
const TEXTURE_PATH: [&str; 10] = [
    "texture\\effect",
    "texture\\ui",
    "texture\\character",
    "texture\\object",
    "texture\\world",
    "texture\\skill",
    "texture\\item",
    "texture\\etc",
    "texture\\minimap",
    "texture\\notpacked",
];

pub struct Assets {
    game: PathBuf,
    packs: Mutex<HashMap<String, Option<Arc<Pack>>>>,
    items: OnceLock<Option<IniTable>>,
}

fn find_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name)))
}

/// Chemin relatif cherché sans tenir compte de la casse (Windows l'ignore ; on fait de même ailleurs).
fn find_path_ci(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut cur = root.to_path_buf();
    for part in rel.split(['\\', '/']).filter(|p| !p.is_empty()) {
        cur = find_ci(&cur, part)?;
    }
    Some(cur)
}

/// Dossier `Game` d'un client, s'il en a l'air.
pub fn looks_like_game(dir: &Path) -> bool {
    find_ci(dir, "ini").is_some() && find_ci(dir, "texture").is_some() && find_ci(dir, "character").is_some()
}

/// Dossier du client proposé par défaut : celui que le README d'ArchCore indique (`../client/ArchLord/Game`
/// à côté du dépôt), ou ses variantes courantes.
pub fn guess_game_dir(archcore: Option<&Path>) -> Option<PathBuf> {
    let base = archcore?;
    let candidates = [base.join("../client/ArchLord/Game"), base.join("client/ArchLord/Game"), base.join("../client/Game")];
    candidates.into_iter().find(|p| looks_like_game(p)).map(|p| simplify(p.canonicalize().unwrap_or(p)))
}

/// Chemin sans le préfixe `\\?\` que `canonicalize` ajoute sous Windows.
fn simplify(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p,
    }
}

impl Assets {
    pub fn open(game: PathBuf) -> Result<Assets> {
        if !looks_like_game(&game) {
            anyhow::bail!("{} n'est pas le dossier Game d'un client ArchLord (ini, texture, character attendus)", game.display());
        }
        Ok(Assets { game, packs: Mutex::new(HashMap::new()), items: OnceLock::new() })
    }

    pub fn game_dir(&self) -> &Path {
        &self.game
    }

    fn pack(&self, dir: &str) -> Result<Option<Arc<Pack>>> {
        let key = dir.to_ascii_lowercase();
        if let Some(p) = self.packs.lock().unwrap().get(&key) {
            return Ok(p.clone());
        }
        let disk = find_path_ci(&self.game, &key);
        let pack = match disk.as_ref().map(|d| (find_ci(d, "Reference.Dat"), find_ci(d, "Data.Dat"))) {
            Some((Some(r), Some(d))) => {
                let index = PackIndex::parse_encrypted(&std::fs::read(&r)?).with_context(|| format!("index {}", r.display()))?;
                Some(Arc::new(Pack { index, data: Mutex::new(File::open(&d)?) }))
            }
            _ => None,
        };
        self.packs.lock().unwrap().insert(key, pack.clone());
        Ok(pack)
    }

    fn read_entry(pack: &Pack, name: &str) -> Result<Option<Vec<u8>>> {
        let Some(entry) = pack.index.find(name).cloned() else { return Ok(None) };
        let mut f = pack.data.lock().unwrap();
        Ok(Some(pack.index.read_entry(&mut *f, &entry)?))
    }

    /// Fichier du client par son chemin (`texture\item\l0000001.tx1`), selon le système de fichiers
    /// virtuel d'Archonia : paquet du dossier, sinon disque, puis paquet de surcharge `etc`.
    pub fn open_file(&self, path: &str) -> Result<Option<Vec<u8>>> {
        let p = path.replace('/', "\\").to_ascii_lowercase();
        let (dir, file) = p.rsplit_once('\\').unwrap_or(("", p.as_str()));
        let mut found = match self.pack(dir)? {
            Some(pack) => Self::read_entry(&pack, file)?,
            None => find_path_ci(&self.game, &p).map(std::fs::read).transpose()?,
        };
        if found.is_none() && dir != OVERLAY_DIR {
            if let Some(pack) = self.pack(OVERLAY_DIR)? {
                if let Some(raw) = Self::read_entry(&pack, &p)? {
                    found = Some(decrypt_overlay_entry(&raw).map_err(|e| anyhow!("{p} (paquet etc) : {e}"))?);
                }
            }
        }
        Ok(found)
    }

    /// Table d'objets du client : `ItemTemplateAll.ini` puis `ItemTemplateAll2.ini` (objets récents).
    fn item_table(&self) -> Option<&IniTable> {
        self.items
            .get_or_init(|| {
                let mut table = IniTable::from_encrypted(&self.open_file("ini\\ItemTemplateAll.ini").ok()??);
                if let Ok(Some(raw)) = self.open_file("ini\\ItemTemplateAll2.ini") {
                    table.merge_positional(IniTable::from_encrypted(&raw));
                }
                Some(table)
            })
            .as_ref()
    }

    /// Valeur numérique de la colonne `column` (par son nom) pour l'objet `tid`.
    fn item_column(&self, tid: i64, column: &str) -> Option<i64> {
        let table = self.item_table()?;
        let key = table.section("")?.entries.iter().find(|(_, n)| n.eq_ignore_ascii_case(column)).map(|(k, _)| k.clone())?;
        table.section(&tid.to_string())?.get(&key)?.trim().parse().ok()
    }

    /// Première texture d'un dictionnaire `.tx1` chiffré.
    fn decode_tx1(raw: &[u8], name: &str) -> Result<Image> {
        let dict = TextureDictionary::parse(&capi_crypt(KEY_TEXTURE, raw)).with_context(|| format!("dictionnaire {name}"))?;
        let tex = dict.textures.first().ok_or_else(|| anyhow!("dictionnaire {name} vide"))?;
        let rgba = tex.to_rgba8().with_context(|| format!("texture {name}"))?;
        let mip = tex.mips.first().ok_or_else(|| anyhow!("texture {name} sans image"))?;
        Ok(Image { width: mip.width, height: mip.height, rgba })
    }

    fn decode_png(raw: &[u8]) -> Option<Image> {
        let (rgba, width, height) = crate::ui::decode_png(raw)?;
        Some(Image { width, height, rgba })
    }

    /// Image `nom` d'un dossier : `.tx1`, sinon `.png`.
    fn image_in(&self, dir: &str, name: &str) -> Result<Option<Image>> {
        if let Some(raw) = self.open_file(&format!("{dir}\\{name}.tx1"))? {
            return Self::decode_tx1(&raw, name).map(Some);
        }
        Ok(self.open_file(&format!("{dir}\\{name}.png"))?.and_then(|raw| Self::decode_png(&raw)))
    }

    /// Icône d'un objet : colonne TEXTURE d'ItemTemplateAll, fichier `l%07x` (hexadécimal) de texture\item.
    pub fn item_icon(&self, tid: i64) -> Result<Option<Image>> {
        let Some(texture) = self.item_column(tid, "TEXTURE").filter(|t| *t > 0) else { return Ok(None) };
        self.image_in("texture\\item", &format!("l{texture:07x}"))
    }

    /// Icône d'une compétence : nom de SKILLTEMPLATE.ini (P0000001…), dans texture\skill.
    pub fn skill_icon(&self, name: &str) -> Result<Option<Image>> {
        if name.trim().is_empty() {
            return Ok(None);
        }
        self.image_in("texture\\skill", &name.trim().to_ascii_lowercase())
    }

    /// Texture d'un matériau, cherchée dans les dossiers de textures du client.
    fn material_texture(&self, name: &str) -> Option<Image> {
        let lower = name.to_ascii_lowercase();
        // Noms avec l'extension de l'image source (`Anduril_DIFF.png`) : les deux formes sont essayées.
        let stem = [".png", ".jpg", ".bmp", ".tga", ".dds"].iter().find_map(|e| lower.strip_suffix(e)).map(str::to_string);
        for file in std::iter::once(lower.clone()).chain(stem) {
            for dir in TEXTURE_PATH {
                if let Ok(Some(raw)) = self.open_file(&format!("{dir}\\{file}.tx1")) {
                    if let Ok(img) = Self::decode_tx1(&raw, &file) {
                        return Some(img);
                    }
                }
            }
        }
        None
    }

    fn clump(&self, name: &str) -> Result<Option<Clump>> {
        let Some(raw) = self.open_file(&format!("character\\{name}"))? else { return Ok(None) };
        Ok(Some(Clump::parse(&raw).with_context(|| format!("modèle {name}"))?))
    }

    /// Modèle d'une créature ou d'un PNJ : corps `a…` (colonne DFF) et, s'il n'a pas de géométrie
    /// (personnages jouables), armure par défaut `b…` avec le premier visage et la première coiffure
    /// (`character\defaulthead\face\v%07x` = TID × 0x200, `…\hair\v%07x` = TID × 0x100, comme Archonia).
    pub fn creature_model(&self, tid: i64, dff: i64, armour: Option<i64>) -> Result<Option<Model>> {
        let mut model = Model::default();
        if dff > 0 {
            let name = format!("a{dff:07x}.ecl");
            if let Some(c) = self.clump(&name)? {
                model.files.push(name);
                add_clump(&mut model, &c, true);
            }
        }
        if model.parts.is_empty() {
            if let Some(b) = armour.filter(|b| *b > 0) {
                let name = format!("b{b:07x}.ecl");
                if let Some(c) = self.clump(&name)? {
                    model.files.push(name);
                    add_clump(&mut model, &c, true);
                    for (dir, file) in [("face", format!("v{:07x}.ecl", tid * 0x200)), ("hair", format!("v{:07x}.ecl", tid * 0x100))] {
                        if let Some(raw) = self.open_file(&format!("character\\defaulthead\\{dir}\\{file}"))? {
                            if let Ok(head) = Clump::parse(&raw) {
                                model.files.push(file);
                                add_clump(&mut model, &head, true);
                            }
                        }
                    }
                }
            }
        }
        self.finish(model)
    }

    /// Modèle d'un objet : colonne BASE_DFF d'ItemTemplateAll, fichier `d%07x.ecl`.
    pub fn item_model(&self, tid: i64) -> Result<Option<Model>> {
        let Some(dff) = self.item_column(tid, "BASE_DFF").filter(|d| *d > 0) else { return Ok(None) };
        let name = format!("d{dff:07x}.ecl");
        let mut model = Model::default();
        if let Some(c) = self.clump(&name)? {
            model.files.push(name);
            add_clump(&mut model, &c, false);
        }
        self.finish(model)
    }

    fn finish(&self, mut model: Model) -> Result<Option<Model>> {
        if model.parts.is_empty() {
            return Ok(None);
        }
        let names: Vec<String> = model.parts.iter().filter_map(|p| p.texture.clone()).collect();
        for name in names {
            if !model.textures.contains_key(&name) {
                if let Some(img) = self.material_texture(&name) {
                    model.textures.insert(name, img);
                }
            }
        }
        Ok(Some(model))
    }
}

/// Ajoute les géométries d'un clump, placées par la matrice de leur cadre ; les bandes de triangles
/// (tristrips) sont dépliées. `rooted` : le cadre 0 ramené à l'identité, comme le fait le client pour les
/// personnages.
fn add_clump(model: &mut Model, clump: &Clump, rooted: bool) {
    let matrices = if rooted { clump.world_matrices_rooted() } else { clump.world_matrices() };
    for atomic in &clump.atomics {
        let Some(geom) = clump.geometries.get(atomic.geometry as usize) else { continue };
        let m = matrices.get(atomic.frame as usize).copied().unwrap_or_default();
        // Une géométrie avec skin est déjà dans le repère du modèle (pose de repos).
        let m = if geom.skin.is_some() { glam::Mat4::IDENTITY } else { m };
        let positions: Vec<[f32; 3]> = geom.vertices.iter().map(|v| m.transform_point3(*v).to_array()).collect();
        let normals: Vec<[f32; 3]> = if geom.normals.len() == geom.vertices.len() {
            geom.normals.iter().map(|n| m.transform_vector3(*n).normalize_or_zero().to_array()).collect()
        } else {
            vec![[0.0, 1.0, 0.0]; positions.len()]
        };
        let uvs: Vec<[f32; 2]> = geom.uv_sets.first().cloned().filter(|u| u.len() == positions.len()).unwrap_or_else(|| vec![[0.0, 0.0]; positions.len()]);
        let n = positions.len() as u32;
        let mut by_material: std::collections::BTreeMap<u32, Vec<u32>> = Default::default();
        if !geom.meshes.is_empty() {
            for mesh in &geom.meshes {
                let list = by_material.entry(mesh.material).or_default();
                if geom.tristrip {
                    for (i, tri) in mesh.indices.windows(3).enumerate() {
                        if tri[0] == tri[1] || tri[1] == tri[2] || tri[0] == tri[2] {
                            continue;
                        }
                        if i % 2 == 0 {
                            list.extend_from_slice(&[tri[0], tri[1], tri[2]]);
                        } else {
                            list.extend_from_slice(&[tri[1], tri[0], tri[2]]);
                        }
                    }
                } else {
                    list.extend_from_slice(&mesh.indices);
                }
            }
        } else {
            for tri in &geom.triangles {
                by_material.entry(tri.material as u32).or_default().extend(tri.v.iter().map(|v| *v as u32));
            }
        }
        for (material, indices) in by_material {
            let indices: Vec<u32> = indices.chunks_exact(3).filter(|t| t.iter().all(|i| *i < n)).flatten().copied().collect();
            if indices.is_empty() {
                continue;
            }
            let mat = geom.materials.get(material as usize);
            model.parts.push(Part {
                positions: positions.clone(),
                normals: normals.clone(),
                uvs: uvs.clone(),
                indices,
                texture: mat.and_then(|m| m.texture.as_ref()).map(|t| t.name.clone()).filter(|n| !n.is_empty()),
                color: mat.map(|m| m.color).unwrap_or([255; 4]),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sur un vrai client : `ARCHFORGE_TEST_GAME=<…>/client/ArchLord/Game cargo test assets -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn assets_sur_un_vrai_client() {
        let game = PathBuf::from(std::env::var("ARCHFORGE_TEST_GAME").expect("ARCHFORGE_TEST_GAME"));
        let a = Assets::open(game).unwrap();
        for tid in [1, 190, 20091, 22116, 60731] {
            let icon = a.item_icon(tid).unwrap().unwrap_or_else(|| panic!("icône de l'objet {tid}"));
            assert_eq!((icon.width, icon.height), (50, 50), "objet {tid}");
            assert_eq!(icon.rgba.len(), 50 * 50 * 4);
        }
        let skill = a.skill_icon("P0000001").unwrap().expect("icône de Dual Slash");
        assert_eq!((skill.width, skill.height), (50, 50));
        let npc = a.creature_model(584, 584, None).unwrap().expect("modèle du PNJ 584");
        eprintln!("PNJ 584 : {:?}, {} triangles, {} textures", npc.files, npc.triangle_count(), npc.textures.len());
        assert!(npc.triangle_count() > 100 && !npc.textures.is_empty());
        let player = a.creature_model(96, 96, Some(96)).unwrap().expect("modèle du chevalier");
        eprintln!("Chevalier : {:?}, {} triangles", player.files, player.triangle_count());
        assert!(player.files.iter().any(|f| f.starts_with('b')), "corps pris dans l'armure par défaut");
        assert!(player.files.iter().filter(|f| f.starts_with('v')).count() == 2, "visage et coiffure : {:?}", player.files);
        let bow = a.item_model(1).unwrap().expect("modèle de l'arc court");
        eprintln!("Arc court : {:?}, {} triangles, {} textures", bow.files, bow.triangle_count(), bow.textures.len());
    }
}
