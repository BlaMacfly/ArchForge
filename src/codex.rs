//! Répertoire du jeu, à la manière de Wowhead : une recherche sur toutes les sortes d'entrées (objets,
//! créatures, PNJ, quêtes, compétences, titres, régions, points de téléportation, objets du monde) et une
//! fiche de consultation par entrée, qui croise ce que les éditeurs montrent séparément : où se vend un objet
//! et par quel PNJ, qui le lâche, quelles quêtes le donnent ou le demandent, recettes, récolte, apparitions et
//! région de chaque position.
//!
//! Lecture seule : la modification passe par les éditeurs (`defs/`), que la fiche ouvre.

use anyhow::{bail, Result};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

use crate::db::Db;
use crate::editor::display;
use crate::model::CREATURE_NAME;
use crate::sql::Row;

// ------------------------------------------------------------------ sortes d'entrées

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Item,
    Creature,
    Npc,
    Quest,
    Skill,
    Title,
    Region,
    Teleport,
    Object,
}

impl Kind {
    pub const ALL: [Kind; 9] = [Kind::Item, Kind::Creature, Kind::Npc, Kind::Quest, Kind::Skill, Kind::Title, Kind::Region, Kind::Teleport, Kind::Object];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Item => "Objet",
            Kind::Creature => "Créature",
            Kind::Npc => "PNJ",
            Kind::Quest => "Quête",
            Kind::Skill => "Compétence",
            Kind::Title => "Titre",
            Kind::Region => "Région",
            Kind::Teleport => "Téléportation",
            Kind::Object => "Objet du monde",
        }
    }

    pub fn plural(self) -> &'static str {
        match self {
            Kind::Item => "Objets",
            Kind::Creature => "Créatures",
            Kind::Npc => "PNJ",
            Kind::Quest => "Quêtes",
            Kind::Skill => "Compétences",
            Kind::Title => "Titres",
            Kind::Region => "Régions",
            Kind::Teleport => "Téléportation",
            Kind::Object => "Objets du monde",
        }
    }

    /// Éditeur qui modifie cette sorte d'entrée.
    pub fn editor_route(self) -> Option<&'static str> {
        match self {
            Kind::Item => Some("item"),
            Kind::Creature => Some("creature"),
            Kind::Npc => Some("npc"),
            Kind::Quest => Some("quest"),
            Kind::Skill => Some("skill"),
            Kind::Title => Some("title"),
            Kind::Region => Some("region"),
            Kind::Teleport => Some("teleport"),
            Kind::Object => None,
        }
    }

    /// Sorte d'entrée du répertoire qui correspond à un éditeur.
    pub fn from_route(route: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.editor_route() == Some(route))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub kind: Kind,
    pub id: Value,
}

/// Case d'une fiche : un texte, éventuellement un lien vers une autre fiche.
#[derive(Clone, Debug, Default)]
pub struct Cell {
    pub text: String,
    pub link: Option<Link>,
}

fn t(text: impl Into<String>) -> Cell {
    Cell { text: text.into(), link: None }
}

fn l(text: impl Into<String>, kind: Kind, id: impl Into<Value>) -> Cell {
    Cell { text: text.into(), link: Some(Link { kind, id: id.into() }) }
}

#[derive(Clone, Debug, Default)]
pub struct Section {
    pub title: String,
    pub note: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Cell>>,
}

fn section(title: &str, note: &str, columns: &[&str]) -> Section {
    Section { title: title.into(), note: note.into(), columns: columns.iter().map(|c| c.to_string()).collect(), rows: Vec::new() }
}

/// Position dans le monde (X, Z), pour la carte de la fiche.
#[derive(Clone, Debug)]
pub struct Point {
    pub x: f64,
    pub z: f64,
    pub label: String,
}

/// Ce qu'il faut pour montrer l'image ou le modèle d'une entrée (résolu par `assets.rs`).
#[derive(Clone, Debug, PartialEq)]
pub enum Visual {
    ItemIcon(i64),
    /// Nom de l'icône (SKILL_TEXTURE de SKILLTEMPLATE.ini : P0000001…).
    SkillIcon(String),
    /// Numéros de modèle du corps (DFF) et de l'armure par défaut (DEFAULT_ARMOUR_DFF).
    CreatureModel { tid: i64, dff: i64, armour: i64 },
    ItemModel(i64),
}

/// Modèle d'un modèle de personnage : clés DFF et DEFAULT_ARMOUR_DFF de character_template.raw.
fn creature_visual(db: &Db, tid: i64) -> Option<Visual> {
    let row = one(db, "SELECT raw FROM character_template WHERE tid = ?", &[Value::from(tid)]).ok()??;
    let raw = json_obj(row.get("raw"));
    let dff = key_i(&raw, "DFF");
    (dff > 0).then(|| Visual::CreatureModel { tid, dff, armour: key_i(&raw, "DEFAULT_ARMOUR_DFF") })
}

#[derive(Clone, Debug)]
pub struct Fiche {
    pub kind: Kind,
    pub id: Value,
    pub title: String,
    pub subtitle: String,
    pub facts: Vec<(String, Cell)>,
    pub sections: Vec<Section>,
    pub points: Vec<Point>,
    pub visuals: Vec<Visual>,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub kind: Kind,
    pub id: Value,
    pub name: String,
    pub detail: String,
}

// ------------------------------------------------------------------ outils

fn s(row: &Row, col: &str) -> String {
    row.get(col).map(display).unwrap_or_default()
}

fn n(row: &Row, col: &str) -> i64 {
    row.get(col).and_then(as_i64).unwrap_or(0)
}

fn as_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(x) => x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)),
        // Les tables du client gardent « a;b » : seul le premier nombre compte, comme pour le serveur.
        Value::String(t) => t.split(';').next()?.trim().parse::<f64>().ok().map(|f| f as i64),
        _ => None,
    }
}

fn f(row: &Row, col: &str) -> f64 {
    row.get(col).and_then(|v| v.as_f64().or_else(|| display(v).parse().ok())).unwrap_or(0.0)
}

fn json_obj(v: Option<&Value>) -> serde_json::Map<String, Value> {
    match v {
        Some(Value::Object(o)) => o.clone(),
        Some(Value::String(t)) => serde_json::from_str::<Value>(t).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default(),
        _ => Default::default(),
    }
}

fn json_list(v: Option<&Value>) -> Vec<Value> {
    match v {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::String(t)) => serde_json::from_str::<Value>(t).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn key(o: &serde_json::Map<String, Value>, k: &str) -> String {
    o.get(k).map(display).unwrap_or_default()
}

fn key_i(o: &serde_json::Map<String, Value>, k: &str) -> i64 {
    o.get(k).and_then(as_i64).unwrap_or(0)
}

fn fmt_pct(per: f64, base: f64) -> String {
    let p = per * 100.0 / base;
    if p >= 10.0 {
        format!("{p:.0} %")
    } else if p >= 1.0 {
        format!("{p:.1} %")
    } else {
        format!("{p:.3} %")
    }
}

fn thousands(x: i64) -> String {
    let digits = x.abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('\u{202f}');
        }
        out.push(c);
    }
    if x < 0 {
        format!("-{out}")
    } else {
        out
    }
}

fn position(x: f64, y: f64, z: f64) -> String {
    format!("{:.0}, {:.0}, {:.0}", x, y, z)
}

fn ids_param(ids: &[i64]) -> (String, Vec<Value>) {
    (vec!["?"; ids.len().max(1)].join(", "), if ids.is_empty() { vec![Value::from(-1)] } else { ids.iter().map(|i| Value::from(*i)).collect() })
}

const RACES: [&str; 5] = ["toutes", "humain", "orc", "elfe de lune", "Dragon Scion"];
const CLASSES: [&str; 5] = ["toutes", "combattant", "tireur", "scion", "mage"];

fn list_labels(text: &str, names: &[&str]) -> String {
    let v: Vec<String> = text
        .split(';')
        .filter_map(|p| p.trim().parse::<usize>().ok())
        .map(|i| names.get(i).map(|s| s.to_string()).unwrap_or_else(|| i.to_string()))
        .collect();
    if v.is_empty() {
        "toutes".into()
    } else {
        v.join(", ")
    }
}

// ------------------------------------------------------------------ noms

/// Noms en français quand une traduction existe (localized_text), sinon le nom d'origine.
fn french(db: &Db, kind: &str, ids: &[i64]) -> HashMap<i64, String> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let (marks, mut params) = ids_param(ids);
    params.insert(0, Value::from(kind));
    db.select_maps("world", &format!("SELECT ref_id, text FROM localized_text WHERE kind = ? AND lang = 'fr' AND ref_id IN ({marks})"), &params)
        .unwrap_or_default()
        .into_iter()
        .map(|r| (n(&r, "ref_id"), s(&r, "text")))
        .collect()
}

fn names(db: &Db, sql_from: &str, key_col: &str, name_expr: &str, ids: &[i64]) -> HashMap<i64, String> {
    if ids.is_empty() {
        return HashMap::new();
    }
    let (marks, params) = ids_param(ids);
    db.select_maps("world", &format!("SELECT {key_col} AS k, {name_expr} AS n FROM {sql_from} WHERE {key_col} IN ({marks})"), &params)
        .unwrap_or_default()
        .into_iter()
        .map(|r| (n(&r, "k"), s(&r, "n")))
        .collect()
}

fn item_names(db: &Db, ids: &[i64]) -> HashMap<i64, String> {
    names(db, "item_data", "tid", "name", ids)
}

fn creature_names(db: &Db, ids: &[i64]) -> HashMap<i64, String> {
    names(db, "character_template ct LEFT JOIN character_data_table d ON d.tid = ct.tid", "ct.tid", CREATURE_NAME, ids)
}

fn quest_names(db: &Db, ids: &[i64]) -> HashMap<i64, String> {
    let mut m = names(db, "quest_template", "tid", "name", ids);
    m.extend(french(db, "quest_name", ids));
    m
}

fn npc_names(db: &Db, ids: &[i64]) -> HashMap<i64, String> {
    let mut m = names(db, "npc_spawn", "id", "name", ids);
    m.extend(french(db, "npc_name", ids));
    m
}

fn name_or(map: &HashMap<i64, String>, id: i64) -> String {
    map.get(&id).cloned().unwrap_or_else(|| format!("#{id}"))
}

// ------------------------------------------------------------------ régions

/// Noms des régions : glossaire français du client, puis traductions, puis nom d'origine.
fn region_names(db: &Db) -> HashMap<i64, String> {
    let mut out: HashMap<i64, String> = db
        .select_maps(
            "world",
            "SELECT r.id, COALESCE(g.name, r.name) AS name FROM region_template r LEFT JOIN region_glossary g ON g.korean_name = r.name AND g.lang = 'fr'",
            &[],
        )
        .unwrap_or_default()
        .into_iter()
        .map(|r| (n(&r, "id"), s(&r, "name")))
        .collect();
    let ids: Vec<i64> = out.keys().copied().collect();
    out.extend(french(db, "region_name", &ids));
    out
}

/// Numéro de région de chaque position, d'après la carte serveur (`map_segment`) : secteurs de 6400 unités
/// depuis -2 560 000, 16 × 16 segments de 400 unités, région dans les octets 2-3 de chaque segment.
pub fn region_ids(db: &Db, points: &[(f64, f64)]) -> Vec<Option<i64>> {
    const ORIGIN: f64 = 2_560_000.0;
    let cell = |x: f64, z: f64| {
        let (ox, oz) = (x + ORIGIN, z + ORIGIN);
        if ox < 0.0 || oz < 0.0 {
            return None;
        }
        let (sx, sz) = ((ox / 6400.0).floor() as i64, (oz / 6400.0).floor() as i64);
        let (cx, cz) = (((ox % 6400.0) / 400.0).floor() as usize, ((oz % 6400.0) / 400.0).floor() as usize);
        Some(((sx, sz), cz * 16 + cx))
    };
    let cells: Vec<Option<((i64, i64), usize)>> = points.iter().map(|(x, z)| cell(*x, *z)).collect();
    let mut sectors: Vec<(i64, i64)> = cells.iter().flatten().map(|(s, _)| *s).collect();
    sectors.sort();
    sectors.dedup();
    let blobs = db.map_segments(&sectors).unwrap_or_default();
    cells
        .into_iter()
        .map(|c| {
            let (sector, idx) = c?;
            let b = blobs.get(&sector)?;
            let v = b.get(idx * 4..idx * 4 + 4)?;
            Some(u16::from_le_bytes([v[2], v[3]]) as i64)
        })
        .collect()
}

struct Locator {
    names: HashMap<i64, String>,
}

impl Locator {
    fn new(db: &Db) -> Self {
        Locator { names: region_names(db) }
    }

    /// Case « Région » pour chaque position.
    fn cells(&self, db: &Db, points: &[(f64, f64)]) -> Vec<Cell> {
        region_ids(db, points)
            .into_iter()
            .map(|r| match r {
                Some(id) => l(self.names.get(&id).cloned().unwrap_or_else(|| format!("région {id}")), Kind::Region, id),
                None => t("—"),
            })
            .collect()
    }
}

// ------------------------------------------------------------------ PNJ et leurs fonctions

/// Fonctions des PNJ (npc.ini, `world/npcs.rs`).
pub fn npc_function_label(n: i64) -> String {
    crate::defs::npc_function(n).map(str::to_string).unwrap_or_else(|| format!("fonction {n}"))
}

/// Un événement d'un PNJ : sa fonction et ses paramètres, dans l'ordre de npc.ini.
#[derive(Clone, Debug)]
pub struct NpcEvent {
    pub function: i64,
    pub params: Vec<(String, String)>,
}

impl NpcEvent {
    fn values(&self, key: &str) -> Vec<i64> {
        self.params.iter().filter(|(k, _)| k == key).filter_map(|(_, v)| v.trim().parse().ok()).collect()
    }
}

/// Événements d'un PNJ : chaque « Function » en ouvre un, jusqu'au suivant ou à « EnumEnd ».
pub fn npc_events(raw: &Value) -> Vec<NpcEvent> {
    let mut out: Vec<NpcEvent> = Vec::new();
    for pair in json_list(Some(raw)) {
        let Some(p) = pair.as_array() else { continue };
        let (k, v) = (p.first().map(display).unwrap_or_default(), p.get(1).map(display).unwrap_or_default());
        if k == "Function" {
            out.push(NpcEvent { function: v.trim().parse().unwrap_or(-1), params: Vec::new() });
        } else if k == "EnumEnd" {
            break;
        } else if let Some(e) = out.last_mut() {
            e.params.push((k, v));
        }
    }
    out
}

/// Listes de boutique d'un PNJ : tous les « Template » de ses fonctions 9, dans l'ordre (ArchCore en enchaîne
/// plusieurs depuis la boutique des Shrines).
pub fn npc_shops(raw: &Value) -> Vec<i64> {
    npc_events(raw).iter().filter(|e| e.function == 9).flat_map(|e| e.values("Template")).collect()
}

fn npc_quest_groups(raw: &Value) -> Vec<i64> {
    npc_events(raw).iter().filter(|e| e.function == 27).flat_map(|e| e.values("QuestGroupID")).collect()
}

/// PNJ qui vendent la liste de boutique `template` : (id, nom, position x y z).
pub fn npcs_selling(db: &Db, template: i64) -> Result<Vec<Row>> {
    let all = db.select_maps("world", "SELECT id, name, tid, pos_x, pos_y, pos_z, raw FROM npc_spawn ORDER BY id", &[])?;
    Ok(all.into_iter().filter(|r| npc_shops(r.get("raw").unwrap_or(&Value::Null)).contains(&template)).map(|mut r| {
        r.remove("raw");
        r
    }).collect())
}

// ------------------------------------------------------------------ recherche

/// Recherche sur les sortes demandées : par identifiant exact (nombre) ou par nom (texte contenu).
pub fn search(db: &Db, term: &str, kinds: &[Kind], limit: usize) -> Result<Vec<Hit>> {
    let term = term.trim();
    let number = term.parse::<i64>().ok();
    let id = Value::from(number.unwrap_or(i64::MIN));
    let like = Value::String(format!("%{term}%"));
    let mut hits = Vec::new();
    for kind in kinds {
        let (sql, params): (String, Vec<Value>) = match kind {
            Kind::Item => (
                format!("SELECT tid AS id, name, CONCAT('niveau ', level) AS detail FROM item_data WHERE tid = ? OR name LIKE ? ORDER BY tid LIMIT {limit}"),
                vec![id.clone(), like.clone()],
            ),
            Kind::Creature => (
                format!(
                    "SELECT ct.tid AS id, {CREATURE_NAME} AS name, CONCAT('niveau ', COALESCE(JSON_VALUE(d.data, '$.LVL'), ct.level)) AS detail \
                     FROM character_template ct LEFT JOIN character_data_table d ON d.tid = ct.tid WHERE ct.tid = ? OR {CREATURE_NAME} LIKE ? ORDER BY ct.tid LIMIT {limit}"
                ),
                vec![id.clone(), like.clone()],
            ),
            Kind::Npc => (
                format!(
                    "SELECT n.id, COALESCE(t.text, n.name) AS name, n.name AS detail FROM npc_spawn n \
                     LEFT JOIN localized_text t ON t.kind = 'npc_name' AND t.lang = 'fr' AND t.ref_id = n.id \
                     WHERE n.id = ? OR n.name LIKE ? OR t.text LIKE ? ORDER BY n.id LIMIT {limit}"
                ),
                vec![id.clone(), like.clone(), like.clone()],
            ),
            Kind::Quest => (
                format!(
                    "SELECT q.tid AS id, COALESCE(t.text, q.name) AS name, CONCAT('niveau ', COALESCE(JSON_VALUE(q.data, '$.Need_Level_Min'), '?')) AS detail \
                     FROM quest_template q LEFT JOIN localized_text t ON t.kind = 'quest_name' AND t.lang = 'fr' AND t.ref_id = q.tid \
                     WHERE q.tid = ? OR q.name LIKE ? OR t.text LIKE ? ORDER BY q.tid LIMIT {limit}"
                ),
                vec![id.clone(), like.clone(), like.clone()],
            ),
            Kind::Skill => (
                format!("SELECT tid AS id, name, '' AS detail FROM skill_template WHERE tid = ? OR name LIKE ? ORDER BY tid LIMIT {limit}"),
                vec![id.clone(), like.clone()],
            ),
            Kind::Title => (
                format!("SELECT tid AS id, name, category AS detail FROM title_template WHERE tid = ? OR name LIKE ? ORDER BY tid LIMIT {limit}"),
                vec![id.clone(), like.clone()],
            ),
            Kind::Region => (
                format!(
                    "SELECT r.id, COALESCE(g.name, r.name) AS name, r.name AS detail FROM region_template r \
                     LEFT JOIN region_glossary g ON g.korean_name = r.name AND g.lang = 'fr' \
                     WHERE r.id = ? OR r.name LIKE ? OR g.name LIKE ? ORDER BY r.id LIMIT {limit}"
                ),
                vec![id.clone(), like.clone(), like.clone()],
            ),
            Kind::Teleport => (
                format!("SELECT name AS id, name, CONCAT('point ', point_id) AS detail FROM teleport_point WHERE point_id = ? OR name LIKE ? ORDER BY point_id LIMIT {limit}"),
                vec![id.clone(), like.clone()],
            ),
            Kind::Object => (
                format!(
                    "SELECT * FROM ( \
                       SELECT CONCAT('portail:', object_id) AS id, CONCAT('Portail — ', point) AS name, object_id AS num FROM teleport_object \
                       UNION ALL SELECT CONCAT('quete:', object_id), CONCAT('Objet de quête — groupe ', quest_group), object_id FROM quest_object \
                       UNION ALL SELECT CONCAT('gacha:', object_id), CONCAT('Socle de gacha — type ', gacha_type), object_id FROM gacha_object \
                       UNION ALL SELECT CONCAT('raffinage:', object_id), 'Sphère d''alchimie', object_id FROM refinery_object \
                       UNION ALL SELECT CONCAT('resurrection:', id), CONCAT('Point de résurrection — ', name), id FROM resurrection_point \
                       UNION ALL SELECT CONCAT('siege:', id), CONCAT('Résurrection de siège — ', name), id FROM siege_binding \
                     ) o WHERE o.num = ? OR o.name LIKE ? ORDER BY o.name, o.num LIMIT {limit}"
                ),
                vec![id.clone(), like.clone()],
            ),
        };
        let rows = match db.select_maps("world", &sql, &params) {
            Ok(r) => r,
            // Table absente d'une base plus ancienne : la sorte est passée.
            Err(_) => continue,
        };
        hits.extend(rows.into_iter().map(|r| Hit {
            kind: *kind,
            id: r.get("id").cloned().unwrap_or(Value::Null),
            name: s(&r, "name"),
            detail: if r.contains_key("detail") { s(&r, "detail") } else { String::new() },
        }));
    }
    Ok(hits)
}

// ------------------------------------------------------------------ fiches

pub fn fiche(db: &Db, kind: Kind, id: &Value) -> Result<Fiche> {
    match kind {
        Kind::Item => item(db, as_i64(id).unwrap_or(-1)),
        Kind::Creature => creature(db, as_i64(id).unwrap_or(-1)),
        Kind::Npc => npc(db, as_i64(id).unwrap_or(-1)),
        Kind::Quest => quest(db, as_i64(id).unwrap_or(-1)),
        Kind::Skill => skill(db, as_i64(id).unwrap_or(-1)),
        Kind::Title => title(db, as_i64(id).unwrap_or(-1)),
        Kind::Region => region(db, as_i64(id).unwrap_or(-1)),
        Kind::Teleport => teleport(db, &display(id)),
        Kind::Object => object(db, &display(id)),
    }
}

fn empty(kind: Kind, id: Value, title: String) -> Fiche {
    Fiche { kind, id, title, subtitle: String::new(), facts: Vec::new(), sections: Vec::new(), points: Vec::new(), visuals: Vec::new() }
}

fn one(db: &Db, sql: &str, params: &[Value]) -> Result<Option<Row>> {
    Ok(db.select_maps("world", sql, params)?.into_iter().next())
}

/// Quêtes dont une colonne de `data` vaut `value` : (tid, nom, clé).
fn quests_mentioning(db: &Db, value: i64, keys: impl Fn(&str) -> bool) -> Result<Vec<(i64, String, String, serde_json::Map<String, Value>)>> {
    let rows = db.select_maps("world", "SELECT tid, name, data FROM quest_template WHERE JSON_SEARCH(data, 'one', ?) IS NOT NULL ORDER BY tid", &[Value::String(value.to_string())])?;
    let mut out = Vec::new();
    for r in rows {
        let data = json_obj(r.get("data"));
        for (k, v) in &data {
            if keys(k) && as_i64(v) == Some(value) {
                out.push((n(&r, "tid"), s(&r, "name"), k.clone(), data.clone()));
            }
        }
    }
    Ok(out)
}

/// Colonnes de questtemplate.ini qui désignent un objet (et pas sa quantité).
fn is_item_key(k: &str) -> bool {
    ((k.starts_with("Gift_Item") || k.starts_with("SelectItem")) && k.ends_with("_Tid"))
        || ((k.starts_with("ObjectItem") || k.starts_with("DropItem")) && k.ends_with("_TID"))
        || k == "Complete_ItemTid"
        || k == "Quest_TransItemTid"
}

fn item(db: &Db, tid: i64) -> Result<Fiche> {
    let Some(row) = one(db, "SELECT * FROM item_data WHERE tid = ?", &[Value::from(tid)])? else { bail!("objet {tid} introuvable") };
    let raw = json_obj(row.get("raw"));
    let mut fi = empty(Kind::Item, Value::from(tid), s(&row, "name"));
    let fr = french(db, "item_name", &[tid]);
    if let Some(name) = fr.get(&tid) {
        fi.subtitle = format!("{name} — ");
    }
    let label = |v: i64, table: &[(i64, &str)]| table.iter().find(|(k, _)| *k == v).map(|(_, l)| l.to_string()).unwrap_or_else(|| v.to_string());
    fi.subtitle.push_str(&format!(
        "{} · {}",
        label(n(&row, "item_type"), crate::defs::item_type()),
        label(n(&row, "part"), crate::defs::item_part())
    ));
    fi.visuals = vec![Visual::ItemIcon(tid), Visual::ItemModel(tid)];
    let facts = &mut fi.facts;
    facts.push(("TID".into(), t(tid.to_string())));
    facts.push(("Niveau requis".into(), t(key(&raw, "Level"))));
    facts.push(("Races".into(), t(list_labels(&key(&raw, "Race"), &RACES))));
    facts.push(("Classes".into(), t(list_labels(&key(&raw, "Class"), &CLASSES))));
    let (dmin, dmax, def) = (key_i(&raw, "Physical_Min_Damage"), key_i(&raw, "Physical_Max_Damage"), key_i(&raw, "Physical_Defense_Point"));
    if dmin + dmax > 0 {
        facts.push(("Dégâts".into(), t(format!("{dmin} – {dmax}"))));
    }
    if def > 0 {
        facts.push(("Défense".into(), t(def.to_string())));
    }
    let mut price = format!("{} or", thousands(n(&row, "npc_price")));
    if n(&row, "npc_charisma_price") > 0 {
        price.push_str(&format!(" + {} charisme", n(&row, "npc_charisma_price")));
    }
    if n(&row, "npc_shrine_coin") > 0 {
        price.push_str(&format!(" + {} Shrine Coins", n(&row, "npc_shrine_coin")));
    }
    facts.push(("Prix d'achat".into(), t(price)));
    facts.push(("Revente".into(), t(format!("{} or", thousands(n(&row, "pc_price"))))));
    facts.push(("Pile".into(), t(s(&row, "stack"))));
    let dur = key(&raw, "DUR");
    if !dur.is_empty() {
        facts.push(("Durabilité".into(), t(dur)));
    }

    // Vendu par : les PNJ dont une fonction 9 désigne une liste qui contient l'objet.
    let lists = db.select_maps("world", "SELECT template_id, count FROM npc_trade_list WHERE tid = ? ORDER BY template_id", &[Value::from(tid)])?;
    if !lists.is_empty() {
        let mut sec = section("Vendu par", "PNJ dont la boutique (fonction 9 de npc.ini) contient l'objet.", &["PNJ", "Boutique", "Quantité", "Région", "Position"]);
        let wanted: HashMap<i64, String> = lists.iter().map(|r| (n(r, "template_id"), s(r, "count"))).collect();
        let npcs = db.select_maps("world", "SELECT id, name, pos_x, pos_y, pos_z, raw FROM npc_spawn ORDER BY id", &[])?;
        let mut found = Vec::new();
        for r in &npcs {
            for shop in npc_shops(r.get("raw").unwrap_or(&Value::Null)) {
                if let Some(count) = wanted.get(&shop) {
                    found.push((r, shop, count.clone()));
                }
            }
        }
        let names = npc_names(db, &found.iter().map(|(r, _, _)| n(r, "id")).collect::<Vec<_>>());
        let loc = Locator::new(db);
        let regions = loc.cells(db, &found.iter().map(|(r, _, _)| (f(r, "pos_x"), f(r, "pos_z"))).collect::<Vec<_>>());
        for ((r, shop, count), region) in found.iter().zip(regions) {
            let id = n(r, "id");
            sec.rows.push(vec![l(name_or(&names, id), Kind::Npc, id), t(shop.to_string()), t(count.clone()), region, t(position(f(r, "pos_x"), f(r, "pos_y"), f(r, "pos_z")))]);
            fi.points.push(Point { x: f(r, "pos_x"), z: f(r, "pos_z"), label: name_or(&names, id) });
        }
        if sec.rows.is_empty() {
            sec.note = format!("Listes {} : aucun PNJ ne les vend.", wanted.keys().map(|k| k.to_string()).collect::<Vec<_>>().join(", "));
        }
        fi.sections.push(sec);
    }

    // Lâché par : butin propre des monstres.
    let drops = db.select_maps("world", "SELECT monster_tid, min_count, max_count, rate FROM monster_drop WHERE item_tid = ? ORDER BY rate DESC", &[Value::from(tid)])?;
    if !drops.is_empty() {
        let mut sec = section("Lâché par", "Butin propre (itemdroptable.txt) : chance par mort du monstre.", &["Créature", "Chance", "Quantité"]);
        let names = creature_names(db, &drops.iter().map(|r| n(r, "monster_tid")).collect::<Vec<_>>());
        for r in &drops {
            let m = n(r, "monster_tid");
            sec.rows.push(vec![l(name_or(&names, m), Kind::Creature, m), t(fmt_pct(f(r, "rate"), 100_000.0)), t(format!("{} – {}", n(r, "min_count"), n(r, "max_count")))]);
        }
        fi.sections.push(sec);
    }
    let group = key_i(&raw, "GroupID");
    if group > 0 {
        if let Some(g) = one(db, "SELECT name, rate, meditation FROM drop_group WHERE group_id = ?", &[Value::from(group)])? {
            fi.facts.push((
                "Groupe de butin".into(),
                t(format!(
                    "{} (n° {group}, {} par mort, rang {}, poids {})",
                    s(&g, "name"),
                    fmt_pct(f(&g, "rate"), 100_000.0),
                    key(&raw, "DropRank"),
                    key(&raw, "DropRate")
                )),
            ));
        }
    }

    // Quêtes : récompense, objectif, objet remis ou lâché.
    let quests = quests_mentioning(db, tid, is_item_key)?;
    if !quests.is_empty() {
        let mut sec = section("Quêtes", "", &["Quête", "Rôle", "Quantité"]);
        let qnames = quest_names(db, &quests.iter().map(|q| q.0).collect::<Vec<_>>());
        for (qid, _, k, data) in &quests {
            let role = if k.starts_with("Gift_") {
                "récompense"
            } else if k.starts_with("SelectItem") {
                "récompense au choix"
            } else if k.starts_with("Complete_Item") {
                "à rapporter"
            } else if k.starts_with("Quest_TransItem") {
                "remis au départ"
            } else if k.starts_with("DropItem") {
                "lâché pendant la quête"
            } else if k.starts_with("ObjectItem") {
                "à ramasser sur le monde"
            } else {
                k.as_str()
            };
            let count_key = k.replace("_Tid", "_Count").replace("_TID", "_Count").replace("ItemTid", "ItemCount");
            sec.rows.push(vec![l(name_or(&qnames, *qid), Kind::Quest, *qid), t(role), t(key(data, &count_key))]);
        }
        fi.sections.push(sec);
    }

    // Production : recette qui le produit, recettes qui l'utilisent.
    let made = db.select_maps("world", "SELECT result_tid, name, item_level, materials FROM product_compose WHERE result_tid = ?", &[Value::from(tid)]).unwrap_or_default();
    let used = db
        .select_maps("world", "SELECT result_tid, name, item_level, materials FROM product_compose WHERE materials LIKE ? OR materials LIKE ?", &[Value::String(format!("%[{tid},%")), Value::String(format!("%[{tid}, %"))])
        .unwrap_or_default();
    if !made.is_empty() || !used.is_empty() {
        let mut sec = section("Production", "Recettes de cuisine et d'alchimie (product_compose).", &["Recette", "Rôle", "Niveau", "Matériaux"]);
        let mut all_ids = Vec::new();
        for r in made.iter().chain(&used) {
            all_ids.push(n(r, "result_tid"));
            for m in json_list(r.get("materials")) {
                if let Some(id) = m.get(0).and_then(as_i64) {
                    all_ids.push(id);
                }
            }
        }
        let inames = item_names(db, &all_ids);
        for (r, role) in made.iter().map(|r| (r, "produit")).chain(used.iter().map(|r| (r, "matériau"))) {
            let mats: Vec<String> = json_list(r.get("materials"))
                .iter()
                .filter_map(|m| Some(format!("{} × {}", name_or(&inames, m.get(0).and_then(as_i64)?), m.get(1).map(display).unwrap_or_default())))
                .collect();
            let res = n(r, "result_tid");
            sec.rows.push(vec![l(name_or(&inames, res), Kind::Item, res), t(role), t(s(r, "item_level")), t(mats.join(", "))]);
        }
        fi.sections.push(sec);
    }

    // Récolte : ensembles qui contiennent l'objet, et monstres qui les donnent.
    let gathered = db
        .select_maps(
            "world",
            "SELECT g.monster_tid, r.skill_level, r.weight FROM product_result_item r JOIN product_gather g ON g.item_set = r.item_set WHERE r.item_tid = ? ORDER BY g.monster_tid",
            &[Value::from(tid)],
        )
        .unwrap_or_default();
    if !gathered.is_empty() {
        let mut sec = section("Récolte", "Objet tiré en récoltant le cadavre du monstre (compétence de collecte).", &["Créature", "Niveau de compétence", "Poids"]);
        let names = creature_names(db, &gathered.iter().map(|r| n(r, "monster_tid")).collect::<Vec<_>>());
        for r in &gathered {
            let m = n(r, "monster_tid");
            sec.rows.push(vec![l(name_or(&names, m), Kind::Creature, m), t(s(r, "skill_level")), t(s(r, "weight"))]);
        }
        fi.sections.push(sec);
    }

    // Titres qui le coûtent.
    let titles = db
        .select_maps("world", "SELECT tid, name FROM title_template WHERE cost_items LIKE ? OR cost_items LIKE ?", &[Value::String(format!("%[{tid},%")), Value::String(format!("%[{tid}, %"))])
        .unwrap_or_default();
    if !titles.is_empty() {
        let mut sec = section("Titres", "Titres qui demandent cet objet.", &["Titre"]);
        for r in &titles {
            sec.rows.push(vec![l(s(r, "name"), Kind::Title, n(r, "tid"))]);
        }
        fi.sections.push(sec);
    }
    Ok(fi)
}

fn creature(db: &Db, tid: i64) -> Result<Fiche> {
    let Some(ct) = one(db, "SELECT * FROM character_template WHERE tid = ?", &[Value::from(tid)])? else { bail!("créature {tid} introuvable") };
    let data_row = one(db, "SELECT name, data FROM character_data_table WHERE tid = ?", &[Value::from(tid)])?;
    let data = json_obj(data_row.as_ref().and_then(|r| r.get("data")));
    let name = creature_names(db, &[tid]).remove(&tid).unwrap_or_else(|| s(&ct, "name"));
    let mut fi = empty(Kind::Creature, Value::from(tid), name);
    fi.subtitle = format!("modèle {}", s(&ct, "name"));
    fi.visuals = creature_visual(db, tid).into_iter().collect();
    let facts = &mut fi.facts;
    facts.push(("TID".into(), t(tid.to_string())));
    let level = if data.contains_key("LVL") { key(&data, "LVL") } else { s(&ct, "level") };
    facts.push(("Niveau".into(), t(level)));
    for (k, label) in [("MAX_HP", "PV"), ("MAX_MP", "PM"), ("AR", "Précision"), ("AC", "Défense"), ("DR", "Esquive"), ("ATK Speed", "Vitesse d'attaque"), ("Range", "Portée"), ("Exp", "Expérience")] {
        if data.contains_key(k) {
            facts.push((label.into(), t(key(&data, k))));
        }
    }
    if data.contains_key("Min_Damage") {
        facts.push(("Dégâts".into(), t(format!("{} – {}", key(&data, "Min_Damage"), key(&data, "Max_Damage")))));
    }
    if data.contains_key("Geld_Min") {
        facts.push(("Or laissé".into(), t(format!("{} – {}", key(&data, "Geld_Min"), key(&data, "Geld_Max")))));
    }
    if data.contains_key("DropRank") {
        facts.push(("Rang de butin".into(), t(key(&data, "DropRank"))));
    }

    let spawns = db
        .select_maps(
            "world",
            "SELECT name, level, count, respawn_sec, respawn_max_sec, ai_tid, pos_x, pos_y, pos_z FROM monster_spawn WHERE tid = ? ORDER BY id",
            &[Value::from(tid)],
        )
        .unwrap_or_default();
    if !spawns.is_empty() {
        let total: i64 = spawns.iter().map(|r| n(r, "count")).sum();
        let mut sec = section("Apparitions", &format!("{} points, {total} monstres en tout.", spawns.len()), &["Point", "Niveau", "Nombre", "Réapparition", "Région", "Position"]);
        let loc = Locator::new(db);
        let regions = loc.cells(db, &spawns.iter().map(|r| (f(r, "pos_x"), f(r, "pos_z"))).collect::<Vec<_>>());
        for (r, region) in spawns.iter().zip(regions) {
            let respawn = if n(r, "respawn_max_sec") > n(r, "respawn_sec") {
                format!("{} – {} s", n(r, "respawn_sec"), n(r, "respawn_max_sec"))
            } else {
                format!("{} s", n(r, "respawn_sec"))
            };
            sec.rows.push(vec![t(s(r, "name")), t(s(r, "level")), t(s(r, "count")), t(respawn), region, t(position(f(r, "pos_x"), f(r, "pos_y"), f(r, "pos_z")))]);
            fi.points.push(Point { x: f(r, "pos_x"), z: f(r, "pos_z"), label: s(r, "name") });
        }
        fi.sections.push(sec);
    }

    let drops = db.select_maps("world", "SELECT item_tid, min_count, max_count, rate FROM monster_drop WHERE monster_tid = ? ORDER BY rate DESC", &[Value::from(tid)])?;
    if !drops.is_empty() {
        let mut sec = section("Butin", "Butin propre ; s'y ajoutent les groupes de butin, selon le rang de butin du monstre.", &["Objet", "Chance", "Quantité"]);
        let names = item_names(db, &drops.iter().map(|r| n(r, "item_tid")).collect::<Vec<_>>());
        for r in &drops {
            let i = n(r, "item_tid");
            sec.rows.push(vec![l(name_or(&names, i), Kind::Item, i), t(fmt_pct(f(r, "rate"), 100_000.0)), t(format!("{} – {}", n(r, "min_count"), n(r, "max_count")))]);
        }
        fi.sections.push(sec);
    }

    let quests = quests_mentioning(db, tid, |k| k.starts_with("Complete_Monster") && k.ends_with("_Tid"))?;
    if !quests.is_empty() {
        let mut sec = section("Quêtes", "Quêtes qui demandent de tuer cette créature.", &["Quête", "Nombre"]);
        let names = quest_names(db, &quests.iter().map(|q| q.0).collect::<Vec<_>>());
        for (qid, _, k, data) in &quests {
            sec.rows.push(vec![l(name_or(&names, *qid), Kind::Quest, *qid), t(key(data, &k.replace("_Tid", "_Count")))]);
        }
        fi.sections.push(sec);
    }

    let gather = db
        .select_maps(
            "world",
            "SELECT r.item_tid, r.skill_level, r.weight FROM product_gather g JOIN product_result_item r ON r.item_set = g.item_set WHERE g.monster_tid = ? ORDER BY r.skill_level, r.item_tid",
            &[Value::from(tid)],
        )
        .unwrap_or_default();
    if !gather.is_empty() {
        let mut sec = section("Récolte", "Objets tirés en récoltant le cadavre.", &["Objet", "Niveau de compétence", "Poids"]);
        let names = item_names(db, &gather.iter().map(|r| n(r, "item_tid")).collect::<Vec<_>>());
        for r in &gather {
            let i = n(r, "item_tid");
            sec.rows.push(vec![l(name_or(&names, i), Kind::Item, i), t(s(r, "skill_level")), t(s(r, "weight"))]);
        }
        fi.sections.push(sec);
    }

    let npcs = db.select_maps("world", "SELECT id, name FROM npc_spawn WHERE tid = ? ORDER BY id", &[Value::from(tid)]).unwrap_or_default();
    if !npcs.is_empty() {
        let mut sec = section("PNJ de ce modèle", "", &["PNJ"]);
        let names = npc_names(db, &npcs.iter().map(|r| n(r, "id")).collect::<Vec<_>>());
        for r in &npcs {
            let id = n(r, "id");
            sec.rows.push(vec![l(name_or(&names, id), Kind::Npc, id)]);
        }
        fi.sections.push(sec);
    }
    Ok(fi)
}

fn npc(db: &Db, id: i64) -> Result<Fiche> {
    let Some(row) = one(db, "SELECT id, tid, name, pos_x, pos_y, pos_z, raw FROM npc_spawn WHERE id = ?", &[Value::from(id)])? else { bail!("PNJ {id} introuvable") };
    let name = npc_names(db, &[id]).remove(&id).unwrap_or_else(|| s(&row, "name"));
    let mut fi = empty(Kind::Npc, Value::from(id), name);
    fi.subtitle = s(&row, "name");
    let model = n(&row, "tid");
    fi.visuals = creature_visual(db, model).into_iter().collect();
    let (x, y, z) = (f(&row, "pos_x"), f(&row, "pos_y"), f(&row, "pos_z"));
    let loc = Locator::new(db);
    fi.facts.push(("ID".into(), t(id.to_string())));
    fi.facts.push(("Modèle".into(), l(name_or(&creature_names(db, &[model]), model), Kind::Creature, model)));
    fi.facts.push(("Région".into(), loc.cells(db, &[(x, z)]).remove(0)));
    fi.facts.push(("Position".into(), t(position(x, y, z))));
    fi.points.push(Point { x, z, label: fi.title.clone() });
    let raw = row.get("raw").cloned().unwrap_or(Value::Null);
    let events = npc_events(&raw);
    fi.facts.push(("Fonctions".into(), t(events.iter().map(|e| npc_function_label(e.function)).collect::<Vec<_>>().join(", "))));

    let shops = npc_shops(&raw);
    if !shops.is_empty() {
        let (marks, params) = ids_param(&shops);
        let items = db.select_maps("world", &format!("SELECT template_id, idx, tid, count FROM npc_trade_list WHERE template_id IN ({marks}) ORDER BY template_id, idx"), &params)?;
        let prices: HashMap<i64, Row> = {
            let ids: Vec<i64> = items.iter().map(|r| n(r, "tid")).collect();
            let (marks, params) = ids_param(&ids);
            db.select_maps("world", &format!("SELECT tid, name, npc_price, npc_charisma_price, npc_shrine_coin FROM item_data WHERE tid IN ({marks})"), &params)?
                .into_iter()
                .map(|r| (n(&r, "tid"), r))
                .collect()
        };
        let mut sec = section("Vend", &format!("Listes de boutique {} (dans l'ordre).", shops.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(", ")), &["Objet", "Liste", "Quantité", "Prix"]);
        for shop in &shops {
            for r in items.iter().filter(|r| n(r, "template_id") == *shop) {
                let i = n(r, "tid");
                let p = prices.get(&i);
                let mut price = p.map(|p| format!("{} or", thousands(n(p, "npc_price")))).unwrap_or_default();
                if let Some(p) = p {
                    if n(p, "npc_charisma_price") > 0 {
                        price.push_str(&format!(" + {} charisme", n(p, "npc_charisma_price")));
                    }
                    if n(p, "npc_shrine_coin") > 0 {
                        price.push_str(&format!(" + {} Shrine Coins", n(p, "npc_shrine_coin")));
                    }
                }
                let name = p.map(|p| s(p, "name")).unwrap_or_else(|| format!("#{i}"));
                sec.rows.push(vec![l(name, Kind::Item, i), t(shop.to_string()), t(s(r, "count")), t(price)]);
            }
        }
        fi.sections.push(sec);
    }

    let groups = npc_quest_groups(&raw);
    if !groups.is_empty() {
        let mut sec = section("Quêtes", &format!("Groupes de quêtes {}.", groups.iter().map(|g| g.to_string()).collect::<Vec<_>>().join(", ")), &["Quête", "Propose", "Termine"]);
        let (marks, params) = ids_param(&groups);
        let rows = db.select_maps("world", &format!("SELECT give, confirm FROM quest_group WHERE id IN ({marks})"), &params)?;
        let mut quests: BTreeMap<i64, (bool, bool)> = BTreeMap::new();
        for r in &rows {
            for q in json_list(r.get("give")).iter().filter_map(as_i64) {
                quests.entry(q).or_default().0 = true;
            }
            for q in json_list(r.get("confirm")).iter().filter_map(as_i64) {
                quests.entry(q).or_default().1 = true;
            }
        }
        let names = quest_names(db, &quests.keys().copied().collect::<Vec<_>>());
        for (q, (give, confirm)) in quests {
            sec.rows.push(vec![l(name_or(&names, q), Kind::Quest, q), t(if give { "oui" } else { "" }), t(if confirm { "oui" } else { "" })]);
        }
        fi.sections.push(sec);
    }

    let mut sec = section("Événements de npc.ini", "", &["Fonction", "Paramètres"]);
    for e in &events {
        let params: Vec<String> = e.params.iter().filter(|(k, _)| !matches!(k.as_str(), "EventID" | "CondStart" | "CondEnd")).map(|(k, v)| format!("{k} = {v}")).collect();
        sec.rows.push(vec![t(format!("{} ({})", npc_function_label(e.function), e.function)), t(params.join(" · "))]);
    }
    fi.sections.push(sec);
    Ok(fi)
}

fn quest(db: &Db, tid: i64) -> Result<Fiche> {
    let Some(row) = one(db, "SELECT tid, name, data FROM quest_template WHERE tid = ?", &[Value::from(tid)])? else { bail!("quête {tid} introuvable") };
    let data = json_obj(row.get("data"));
    let name = quest_names(db, &[tid]).remove(&tid).unwrap_or_else(|| s(&row, "name"));
    let mut fi = empty(Kind::Quest, Value::from(tid), name);
    fi.subtitle = [key(&data, "ScenarioName"), s(&row, "name")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    fi.facts.push(("TID".into(), t(tid.to_string())));
    fi.facts.push(("Niveau".into(), t(format!("{} – {}", key(&data, "Need_Level_Min"), key(&data, "Need_Level_Max")))));
    fi.facts.push(("Races".into(), t(list_labels(&key(&data, "Need_Race"), &RACES))));
    fi.facts.push(("Classes".into(), t(list_labels(&key(&data, "Need_Class"), &CLASSES))));
    let prev = key_i(&data, "Need_PreviousQuestTid");
    if prev > 0 {
        fi.facts.push(("Quête préalable".into(), l(name_or(&quest_names(db, &[prev]), prev), Kind::Quest, prev)));
    }
    if key_i(&data, "Self_Quest") == 1 {
        fi.facts.push(("Quête personnelle".into(), t("prise et rendue depuis le journal")));
    }

    // Objectifs et récompenses : toutes les colonnes qui désignent une créature ou un objet.
    let mut obj = section("Objectifs", "", &["Objectif", "Quantité"]);
    let mut rew = section("Récompenses", "", &["Récompense", "Quantité"]);
    let mut item_ids = Vec::new();
    let mut monster_ids = Vec::new();
    for (k, v) in &data {
        if let Some(i) = as_i64(v).filter(|i| *i > 0) {
            if k.starts_with("Complete_Monster") && k.ends_with("_Tid") {
                monster_ids.push(i);
            } else if (k.contains("Item") && (k.ends_with("_Tid") || k.ends_with("_TID") || k.ends_with("ItemTid"))) || k == "Quest_TransItemTid" {
                item_ids.push(i);
            }
        }
    }
    let inames = item_names(db, &item_ids);
    let cnames = creature_names(db, &monster_ids);
    for (k, v) in &data {
        let Some(i) = as_i64(v).filter(|i| *i > 0) else { continue };
        let count = |ck: &str| key(&data, ck);
        if k.starts_with("Complete_Monster") && k.ends_with("_Tid") {
            obj.rows.push(vec![l(format!("Tuer : {}", name_or(&cnames, i)), Kind::Creature, i), t(count(&k.replace("_Tid", "_Count")))]);
        } else if k == "Complete_ItemTid" {
            obj.rows.push(vec![l(format!("Rapporter : {}", name_or(&inames, i)), Kind::Item, i), t(count("Complete_ItemCount"))]);
        } else if k.starts_with("ObjectItem") && k.ends_with("_TID") {
            obj.rows.push(vec![l(format!("Ramasser : {}", name_or(&inames, i)), Kind::Item, i), t(count(&k.replace("_TID", "_Count")))]);
        } else if k.starts_with("DropItem") && k.ends_with("_TID") {
            obj.rows.push(vec![l(format!("Objet de quête : {}", name_or(&inames, i)), Kind::Item, i), t(count(&k.replace("_TID", "_Count")))]);
        } else if k == "Quest_TransItemTid" {
            obj.rows.push(vec![l(format!("Remis au départ : {}", name_or(&inames, i)), Kind::Item, i), t(count("Quest_TransItemCount"))]);
        } else if k.starts_with("Gift_Item") && k.ends_with("_Tid") {
            rew.rows.push(vec![l(name_or(&inames, i), Kind::Item, i), t(count(&k.replace("_Tid", "_Count")))]);
        } else if k.starts_with("SelectItem") && k.ends_with("_Tid") {
            rew.rows.push(vec![l(format!("Au choix : {}", name_or(&inames, i)), Kind::Item, i), t(count(&k.replace("_Tid", "_Count")))]);
        }
    }
    if key_i(&data, "Complete_Level") > 0 {
        obj.rows.push(vec![t(format!("Atteindre le niveau {}", key(&data, "Complete_Level"))), t("")]);
    }
    if key_i(&data, "Gift_Exp") > 0 {
        rew.rows.insert(0, vec![t("Expérience"), t(thousands(key_i(&data, "Gift_Exp")))]);
    }
    if key_i(&data, "Gift_Money") > 0 {
        rew.rows.insert(0, vec![t("Or"), t(thousands(key_i(&data, "Gift_Money")))]);
    }
    for sec in [obj, rew] {
        if !sec.rows.is_empty() {
            fi.sections.push(sec);
        }
    }

    // Donnée et rendue par : groupes, puis PNJ (fonction 27) et objets du monde qui les portent.
    let v = Value::String(tid.to_string());
    let groups = db.select_maps(
        "world",
        "SELECT id, JSON_CONTAINS(give, ?) AS g, JSON_CONTAINS(confirm, ?) AS c FROM quest_group WHERE JSON_CONTAINS(give, ?) OR JSON_CONTAINS(confirm, ?)",
        &[v.clone(), v.clone(), v.clone(), v],
    )?;
    if !groups.is_empty() {
        let roles: HashMap<i64, (bool, bool)> = groups.iter().map(|r| (n(r, "id"), (n(r, "g") == 1, n(r, "c") == 1))).collect();
        let mut sec = section("Donnée et rendue par", "", &["Qui", "Propose", "Termine", "Région"]);
        let npcs = db.select_maps("world", "SELECT id, pos_x, pos_z, raw FROM npc_spawn ORDER BY id", &[])?;
        let mut who: Vec<(Cell, (bool, bool), (f64, f64))> = Vec::new();
        let matching: Vec<&Row> = npcs.iter().filter(|r| npc_quest_groups(r.get("raw").unwrap_or(&Value::Null)).iter().any(|g| roles.contains_key(g))).collect();
        let nnames = npc_names(db, &matching.iter().map(|r| n(r, "id")).collect::<Vec<_>>());
        for r in matching {
            let role = npc_quest_groups(r.get("raw").unwrap_or(&Value::Null)).iter().filter_map(|g| roles.get(g)).fold((false, false), |a, b| (a.0 || b.0, a.1 || b.1));
            let id = n(r, "id");
            who.push((l(name_or(&nnames, id), Kind::Npc, id), role, (f(r, "pos_x"), f(r, "pos_z"))));
        }
        let (marks, params) = ids_param(&roles.keys().copied().collect::<Vec<_>>());
        for r in db.select_maps("world", &format!("SELECT object_id, quest_group, pos_x, pos_z FROM quest_object WHERE quest_group IN ({marks})"), &params).unwrap_or_default() {
            let role = roles.get(&n(&r, "quest_group")).copied().unwrap_or_default();
            who.push((l(format!("Objet du monde {}", n(&r, "object_id")), Kind::Object, format!("quete:{}", n(&r, "object_id"))), role, (f(&r, "pos_x"), f(&r, "pos_z"))));
        }
        let loc = Locator::new(db);
        let regions = loc.cells(db, &who.iter().map(|w| w.2).collect::<Vec<_>>());
        for ((cell, (g, c), (x, z)), region) in who.into_iter().zip(regions) {
            fi.points.push(Point { x, z, label: cell.text.clone() });
            sec.rows.push(vec![cell, t(if g { "oui" } else { "" }), t(if c { "oui" } else { "" }), region]);
        }
        fi.sections.push(sec);
    }

    let next = db.select_maps("world", "SELECT tid FROM quest_template WHERE JSON_VALUE(data, '$.Need_PreviousQuestTid') = ?", &[Value::String(tid.to_string())])?;
    if !next.is_empty() {
        let ids: Vec<i64> = next.iter().map(|r| n(r, "tid")).collect();
        let names = quest_names(db, &ids);
        let mut sec = section("Suite", "Quêtes qui demandent d'avoir fini celle-ci.", &["Quête"]);
        for q in ids {
            sec.rows.push(vec![l(name_or(&names, q), Kind::Quest, q)]);
        }
        fi.sections.push(sec);
    }

    let text = french(db, "quest_desc", &[tid]).remove(&tid);
    let mut dialog = section("Textes", "", &["Texte"]);
    if let Some(d) = text {
        dialog.rows.push(vec![t(d)]);
    }
    for k in ["Dialogue_Start", "Dialogue_Progress", "Dialogue_Finish"] {
        let d = key(&data, k);
        if !d.is_empty() {
            dialog.rows.push(vec![t(d.replace("\\\"", "\""))]);
        }
    }
    if !dialog.rows.is_empty() {
        fi.sections.push(dialog);
    }
    Ok(fi)
}

fn skill(db: &Db, tid: i64) -> Result<Fiche> {
    let Some(row) = one(db, "SELECT tid, name, raw FROM skill_template WHERE tid = ?", &[Value::from(tid)])? else { bail!("compétence {tid} introuvable") };
    let mut fi = empty(Kind::Skill, Value::from(tid), s(&row, "name"));
    // Colonne 3 de SKILLTEMPLATE.ini : SKILL_TEXTURE.
    let icon = key(&json_obj(row.get("raw")), "3");
    if !icon.is_empty() {
        fi.visuals = vec![Visual::SkillIcon(icon)];
    }
    fi.facts.push(("TID".into(), t(tid.to_string())));
    if let Some(spec) = one(db, "SELECT spec FROM skill_spec WHERE tid = ?", &[Value::from(tid)])? {
        let spec = json_obj(spec.get("spec"));
        for (k, label) in [("target", "Cible"), ("range", "Zone"), ("attribute", "Attribut"), ("upgradable", "Améliorable")] {
            if spec.contains_key(k) {
                fi.facts.push((label.into(), t(key(&spec, k))));
            }
        }
    }
    let levels = db.select_maps("world", "SELECT level, consts FROM skill_level WHERE tid = ? ORDER BY level", &[Value::from(tid)]).unwrap_or_default();
    if !levels.is_empty() {
        let mut sec = section("Niveaux", "SKILL_CONST.txt (temps en ms, portées en mètres).", &["Niveau", "Niveau requis", "PM", "Incantation", "Recharge", "Dégâts", "Dégâts (%)"]);
        for r in &levels {
            let c = json_obj(r.get("consts"));
            sec.rows.push(vec![t(s(r, "level")), t(key(&c, "require_level")), t(key(&c, "cost_mp")), t(key(&c, "cast_time")), t(key(&c, "recast_time")), t(key(&c, "damage_a")), t(key(&c, "damage_a_PERCENT"))]);
        }
        fi.sections.push(sec);
    }
    let mastery = db.select_maps("world", "SELECT class_tid, tree, total_points FROM skill_mastery WHERE skill_tid = ? ORDER BY class_tid", &[Value::from(tid)]).unwrap_or_default();
    if !mastery.is_empty() {
        let mut sec = section("Maîtrises", "Place dans l'arbre d'une classe (10000 + race : arbre de race).", &["Classe", "Arbre", "Points en tout"]);
        let names = creature_names(db, &mastery.iter().map(|r| n(r, "class_tid")).collect::<Vec<_>>());
        for r in &mastery {
            let c = n(r, "class_tid");
            let class = if c >= 10000 { t(format!("race {}", c - 10000)) } else { l(name_or(&names, c), Kind::Creature, c) };
            sec.rows.push(vec![class, t(if n(r, "tree") == 2 { "héroïque" } else { "supérieur" }), t(s(r, "total_points"))]);
        }
        fi.sections.push(sec);
    }
    let items = db
        .select_maps("world", "SELECT tid, name FROM item_data WHERE JSON_VALUE(raw, '$.\"Use skill id\"') = ? ORDER BY tid LIMIT 100", &[Value::String(tid.to_string())])
        .unwrap_or_default();
    if !items.is_empty() {
        let mut sec = section("Objets", "Objets qui lancent cette compétence (« Use skill id »).", &["Objet"]);
        for r in &items {
            sec.rows.push(vec![l(s(r, "name"), Kind::Item, n(r, "tid"))]);
        }
        fi.sections.push(sec);
    }
    let titles = db
        .select_maps("world", "SELECT tid, name FROM title_template WHERE JSON_CONTAINS(skills, ?)", &[Value::String(tid.to_string())])
        .unwrap_or_default();
    if !titles.is_empty() {
        let mut sec = section("Titres", "Titres qui donnent cette compétence.", &["Titre"]);
        for r in &titles {
            sec.rows.push(vec![l(s(r, "name"), Kind::Title, n(r, "tid"))]);
        }
        fi.sections.push(sec);
    }
    Ok(fi)
}

fn title(db: &Db, tid: i64) -> Result<Fiche> {
    let Some(row) = one(db, "SELECT * FROM title_template WHERE tid = ?", &[Value::from(tid)])? else { bail!("titre {tid} introuvable") };
    let mut fi = empty(Kind::Title, Value::from(tid), s(&row, "name"));
    fi.subtitle = s(&row, "category");
    fi.facts.push(("TID".into(), t(tid.to_string())));
    for (c, label) in [("require_level", "Niveau requis"), ("require_class", "Classe requise"), ("cost_geld", "Coût en or")] {
        if n(&row, c) != 0 {
            fi.facts.push((label.into(), t(s(&row, c))));
        }
    }
    let costs = json_list(row.get("cost_items"));
    let firsts = json_list(row.get("first_titles"));
    let skills = json_list(row.get("skills"));
    let inames = item_names(db, &costs.iter().filter_map(|c| c.get(0).and_then(as_i64)).collect::<Vec<_>>());
    let mut sec = section("Conditions et effets", "Listes JSON de titledatatable.txt.", &["Sorte", "Valeur"]);
    for c in &costs {
        if let Some(i) = c.get(0).and_then(as_i64) {
            sec.rows.push(vec![t("Objet payé"), l(format!("{} × {}", name_or(&inames, i), c.get(1).map(display).unwrap_or_default()), Kind::Item, i)]);
        }
    }
    for x in firsts.iter().filter_map(as_i64) {
        sec.rows.push(vec![t("Titre préalable"), l(format!("titre {x}"), Kind::Title, x)]);
    }
    for x in skills.iter().filter_map(as_i64) {
        sec.rows.push(vec![t("Compétence donnée"), l(format!("compétence {x}"), Kind::Skill, x)]);
    }
    for c in json_list(row.get("checks")) {
        sec.rows.push(vec![t("Condition"), t(c.to_string())]);
    }
    for e in json_list(row.get("effects")) {
        sec.rows.push(vec![t("Effet"), t(e.to_string())]);
    }
    if !sec.rows.is_empty() {
        fi.sections.push(sec);
    }
    Ok(fi)
}

fn region(db: &Db, id: i64) -> Result<Fiche> {
    let Some(row) = one(db, "SELECT * FROM region_template WHERE id = ?", &[Value::from(id)])? else { bail!("région {id} introuvable") };
    let names = region_names(db);
    let mut fi = empty(Kind::Region, Value::from(id), names.get(&id).cloned().unwrap_or_else(|| s(&row, "name")));
    fi.subtitle = s(&row, "name");
    fi.facts.push(("ID".into(), t(id.to_string())));
    let parent = n(&row, "parent_id");
    if parent >= 0 {
        fi.facts.push(("Région parente".into(), l(names.get(&parent).cloned().unwrap_or_else(|| parent.to_string()), Kind::Region, parent)));
    }
    let safety = ["sûre", "libre", "dangereuse"].get(n(&row, "safety") as usize).copied().unwrap_or("?");
    fi.facts.push(("Sûreté".into(), t(safety)));
    if n(&row, "level_min") > 0 {
        fi.facts.push(("Niveaux".into(), t(format!("{} – {}", n(&row, "level_min"), n(&row, "level_limit")))));
    }
    let children = db.select_maps("world", "SELECT id FROM region_template WHERE parent_id = ? ORDER BY id", &[Value::from(id)])?;
    if !children.is_empty() {
        let mut sec = section("Sous-régions", "", &["Région"]);
        for r in &children {
            let c = n(r, "id");
            sec.rows.push(vec![l(names.get(&c).cloned().unwrap_or_else(|| c.to_string()), Kind::Region, c)]);
        }
        fi.sections.push(sec);
    }
    let res = db.select_maps("world", "SELECT id, name, pos_x, pos_y, pos_z FROM resurrection_point WHERE region_id = ? ORDER BY id", &[Value::from(id)])?;
    if !res.is_empty() {
        let mut sec = section("Résurrection", "", &["Point", "Position"]);
        for r in &res {
            sec.rows.push(vec![l(s(r, "name"), Kind::Object, format!("resurrection:{}", n(r, "id"))), t(position(f(r, "pos_x"), f(r, "pos_y"), f(r, "pos_z")))]);
            fi.points.push(Point { x: f(r, "pos_x"), z: f(r, "pos_z"), label: s(r, "name") });
        }
        fi.sections.push(sec);
    }
    let glossary = db.select_maps("world", "SELECT lang, name FROM region_glossary WHERE korean_name = ? ORDER BY lang", &[row.get("name").cloned().unwrap_or(Value::Null)]).unwrap_or_default();
    if !glossary.is_empty() {
        let mut sec = section("Noms dans les langues du client", "", &["Langue", "Nom"]);
        for r in &glossary {
            sec.rows.push(vec![t(s(r, "lang")), t(s(r, "name"))]);
        }
        fi.sections.push(sec);
    }
    Ok(fi)
}

fn teleport(db: &Db, name: &str) -> Result<Fiche> {
    let Some(row) = one(db, "SELECT * FROM teleport_point WHERE name = ?", &[Value::from(name)])? else { bail!("point de téléportation « {name} » introuvable") };
    let mut fi = empty(Kind::Teleport, Value::from(name), name.to_string());
    fi.subtitle = format!("point n° {}", s(&row, "point_id"));
    let groups = json_list(row.get("point_groups"));
    let targets = json_list(row.get("target_groups"));
    fi.facts.push(("Groupes".into(), t(groups.iter().map(display).collect::<Vec<_>>().join(", "))));
    fi.facts.push(("Destinations".into(), t(targets.iter().map(display).collect::<Vec<_>>().join(", "))));
    let objects = db.select_maps("world", "SELECT object_id, pos_x, pos_y, pos_z FROM teleport_object WHERE point = ? ORDER BY object_id", &[Value::from(name)])?;
    if !objects.is_empty() {
        let loc = Locator::new(db);
        let regions = loc.cells(db, &objects.iter().map(|r| (f(r, "pos_x"), f(r, "pos_z"))).collect::<Vec<_>>());
        let mut sec = section("Portails", "Objets du monde qui portent ce point.", &["Portail", "Région", "Position"]);
        for (r, region) in objects.iter().zip(regions) {
            let o = n(r, "object_id");
            sec.rows.push(vec![l(format!("portail {o}"), Kind::Object, format!("portail:{o}")), region, t(position(f(r, "pos_x"), f(r, "pos_y"), f(r, "pos_z")))]);
            fi.points.push(Point { x: f(r, "pos_x"), z: f(r, "pos_z"), label: format!("portail {o}") });
        }
        fi.sections.push(sec);
    }
    // Points atteignables : ceux dont un groupe d'arrivée est une destination de ce point.
    let wanted: HashSet<String> = targets.iter().map(display).collect();
    if !wanted.is_empty() {
        let fees: HashMap<String, i64> = db
            .select_maps("world", "SELECT destination, fee FROM teleport_fee WHERE source = ?", &[Value::from(name)])?
            .into_iter()
            .map(|r| (s(&r, "destination"), n(&r, "fee")))
            .collect();
        let mut sec = section("Mène à", "", &["Point", "Prix"]);
        for r in db.select_maps("world", "SELECT name, point_groups FROM teleport_point ORDER BY point_id", &[])? {
            let other = s(&r, "name");
            if other != name && json_list(r.get("point_groups")).iter().any(|g| wanted.contains(&display(g))) {
                let fee = fees.get(&other).map(|f| format!("{} or", thousands(*f))).unwrap_or_default();
                sec.rows.push(vec![l(other.clone(), Kind::Teleport, other), t(fee)]);
            }
        }
        if !sec.rows.is_empty() {
            fi.sections.push(sec);
        }
    }
    Ok(fi)
}

fn object(db: &Db, id: &str) -> Result<Fiche> {
    let (kind, num) = id.split_once(':').unwrap_or(("", id));
    let num: i64 = num.parse().unwrap_or(-1);
    let (sql, label) = match kind {
        "portail" => ("SELECT object_id, point AS detail, pos_x, pos_y, pos_z FROM teleport_object WHERE object_id = ?", "Portail"),
        "quete" => ("SELECT object_id, quest_group AS detail, pos_x, pos_y, pos_z FROM quest_object WHERE object_id = ?", "Objet de quête"),
        "gacha" => ("SELECT object_id, gacha_type AS detail, pos_x, pos_y, pos_z FROM gacha_object WHERE object_id = ?", "Socle de gacha"),
        "raffinage" => ("SELECT object_id, '' AS detail, pos_x, pos_y, pos_z FROM refinery_object WHERE object_id = ?", "Sphère d'alchimie"),
        "resurrection" => ("SELECT id AS object_id, name AS detail, region_id, pos_x, pos_y, pos_z FROM resurrection_point WHERE id = ?", "Point de résurrection"),
        "siege" => ("SELECT id AS object_id, name AS detail, region_id, binding_type, pos_x, pos_y, pos_z FROM siege_binding WHERE id = ?", "Résurrection de siège"),
        _ => bail!("objet du monde « {id} » inconnu"),
    };
    let Some(row) = one(db, sql, &[Value::from(num)])? else { bail!("{label} {num} introuvable") };
    let mut fi = empty(Kind::Object, Value::from(id), format!("{label} {num}"));
    let (x, y, z) = (f(&row, "pos_x"), f(&row, "pos_y"), f(&row, "pos_z"));
    let loc = Locator::new(db);
    fi.facts.push(("Sorte".into(), t(label)));
    fi.facts.push(("Région".into(), loc.cells(db, &[(x, z)]).remove(0)));
    fi.facts.push(("Position".into(), t(position(x, y, z))));
    fi.points.push(Point { x, z, label: fi.title.clone() });
    match kind {
        "portail" => {
            let p = s(&row, "detail");
            fi.subtitle = p.clone();
            fi.facts.push(("Point de téléportation".into(), l(p.clone(), Kind::Teleport, p)));
        }
        "quete" => {
            let g = n(&row, "detail");
            fi.facts.push(("Groupe de quêtes".into(), t(g.to_string())));
            if let Some(gr) = one(db, "SELECT give FROM quest_group WHERE id = ?", &[Value::from(g)])? {
                let ids: Vec<i64> = json_list(gr.get("give")).iter().filter_map(as_i64).collect();
                let names = quest_names(db, &ids);
                let mut sec = section("Quêtes proposées", "", &["Quête"]);
                for q in ids {
                    sec.rows.push(vec![l(name_or(&names, q), Kind::Quest, q)]);
                }
                fi.sections.push(sec);
            }
        }
        "gacha" => fi.facts.push(("Type de tirage".into(), t(format!("{} (1 armes, 2 armures, 3 accessoires, 4 événement, 5 charisme)", s(&row, "detail"))))),
        "resurrection" | "siege" => {
            fi.subtitle = s(&row, "detail");
            let r = n(&row, "region_id");
            fi.facts.push(("Région rattachée".into(), l(region_names(db).get(&r).cloned().unwrap_or_else(|| r.to_string()), Kind::Region, r)));
        }
        _ => {}
    }
    Ok(fi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn evenements_et_boutiques_enchainees() {
        let raw = json!([
            ["Name", "<Anchorville> Event"], ["Function", "21"], ["EventID", "1"], ["Template", "7"],
            ["Function", "9"], ["EventID", "0"], ["NPCTradeStart", "0"], ["Template", "435"], ["Template", "436"], ["Template", "443"], ["Race", "1"], ["NPCTradeEnd", "0"],
            ["Function", "27"], ["QuestGroupID", "12"], ["EnumEnd", "0"]
        ]);
        let ev = npc_events(&raw);
        assert_eq!(ev.iter().map(|e| e.function).collect::<Vec<_>>(), vec![21, 9, 27]);
        assert_eq!(npc_shops(&raw), vec![435, 436, 443], "toutes les listes de la fonction 9, pas le Template du dialogue");
        assert_eq!(npc_quest_groups(&raw), vec![12]);
    }

    #[test]
    fn valeurs_des_tables_du_client() {
        assert_eq!(as_i64(&json!("644")), Some(644));
        assert_eq!(as_i64(&json!("1;2;3")), Some(1));
        assert_eq!(list_labels("1;2", &RACES), "humain, orc");
        assert_eq!(list_labels("", &RACES), "toutes");
        assert_eq!(fmt_pct(500.0, 100_000.0), "0.500 %");
        assert_eq!(fmt_pct(100_000.0, 100_000.0), "100 %");
        assert_eq!(thousands(1234567), "1\u{202f}234\u{202f}567");
    }
}

#[cfg(test)]
mod base {
    use super::*;

    /// Sur une vraie base : `ARCHFORGE_TEST_DB=root:motdepasse@127.0.0.1:3306/archcore_world cargo test repertoire -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn repertoire_sur_une_vraie_base() {
        let db = crate::editor::tests_support::test_db();
        for kind in Kind::ALL {
            let hits = search(&db, "", &[kind], 5).unwrap();
            assert!(!hits.is_empty(), "{} : aucun résultat", kind.label());
            for h in hits.iter().take(3) {
                let fi = fiche(&db, kind, &h.id).unwrap_or_else(|e| panic!("{} {} : {e:#}", kind.label(), h.id));
                eprintln!("{} {} « {} » : {} faits, {} sections ({}), {} points", kind.label(), h.id, fi.title, fi.facts.len(), fi.sections.len(),
                    fi.sections.iter().map(|s| format!("{} {}", s.title, s.rows.len())).collect::<Vec<_>>().join(", "), fi.points.len());
            }
        }
        // Recherche par identifiant.
        assert!(search(&db, "459", &[Kind::Creature], 5).unwrap().iter().any(|h| h.id == Value::from(459)));
        // Région de Darryl (Anchorville, ville de départ des humains).
        let darryl = fiche(&db, Kind::Npc, &Value::from(3)).unwrap();
        eprintln!("Darryl : {:?}", darryl.facts.iter().find(|(k, _)| k == "Région").map(|(_, c)| &c.text));
        assert!(darryl.facts.iter().any(|(k, c)| k == "Région" && c.link.is_some()), "région trouvée par la carte");
    }
}
