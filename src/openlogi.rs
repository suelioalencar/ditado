//! Integração com o OpenLogi: lê e edita o config.toml dele preservando o resto, com backup,
//! o mesmo bloqueio de escrita que o OpenLogi usa e restauração do valor anterior.

use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use crate::config::Link;

const SCHEMA: i64 = 11;
const LABEL: &str = "Ditado";
const ICON: &str = "Keyboard";
const DIRECTIONS: [&str; 5] = ["Up", "Down", "Left", "Right", "Click"];

/// Botões físicos que dá para segurar: (nome no OpenLogi, nome para o usuário).
pub const BUTTONS: [(&str, &str); 6] = [
    ("MiddleClick", "Clique do meio"),
    ("Back", "Voltar (polegar)"),
    ("Forward", "Avançar (polegar)"),
    ("DpiToggle", "Botão sob a roda (ModeShift)"),
    ("GestureButton", "Botão de gestos"),
    ("HapticPanel", "Painel tátil"),
];

/// Os oito espaços do Anel de ações: (nome no OpenLogi, nome para o usuário, ação de fábrica).
pub const SLOTS: [(&str, &str, &str); 8] = [
    ("Top", "Topo", "Cut"),
    ("TopRight", "Topo-direita", "Copy"),
    ("Right", "Direita", "Paste"),
    ("BottomRight", "Base-direita", "BrowserForward"),
    ("Bottom", "Base", "PlayPause"),
    ("BottomLeft", "Base-esquerda", "BrowserBack"),
    ("Left", "Esquerda", "Undo"),
    ("TopLeft", "Topo-esquerda", "Redo"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Button(&'static str),
    Slot(&'static str),
}

impl Target {
    pub fn button(name: &str) -> Option<Target> {
        BUTTONS
            .iter()
            .find(|(id, label)| id.eq_ignore_ascii_case(name) || label.eq_ignore_ascii_case(name))
            .map(|b| Target::Button(b.0))
    }

    pub fn slot(name: &str) -> Option<Target> {
        SLOTS
            .iter()
            .find(|(id, label, _)| {
                id.eq_ignore_ascii_case(name) || label.eq_ignore_ascii_case(name)
            })
            .map(|s| Target::Slot(s.0))
    }

    pub fn id(self) -> &'static str {
        match self {
            Target::Button(s) | Target::Slot(s) => s,
        }
    }

    pub fn kind(self) -> &'static str {
        match self {
            Target::Button(_) => "botao",
            Target::Slot(_) => "anel",
        }
    }

    pub fn from_link(link: &Link) -> Option<Target> {
        match link.tipo.as_str() {
            "botao" => Target::button(&link.alvo),
            "anel" => Target::slot(&link.alvo),
            _ => None,
        }
    }

    pub fn describe(self) -> String {
        match self {
            Target::Button(id) => {
                let label = BUTTONS.iter().find(|b| b.0 == id).map_or(id, |b| b.1);
                format!("o botão \"{label}\"")
            }
            Target::Slot(id) => {
                let label = SLOTS.iter().find(|s| s.0 == id).map_or(id, |s| s.1);
                format!("o espaço \"{label}\" do Anel de ações")
            }
        }
    }
}

pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("DITADO_OPENLOGI_CONFIG") {
        return p.into();
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| Path::new(v).is_absolute())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".config")
        });
    base.join("openlogi").join("config.toml")
}

pub fn parse(source: &str) -> Result<DocumentMut, String> {
    let doc: DocumentMut = source
        .parse()
        .map_err(|e| format!("o config.toml do OpenLogi é inválido: {e}"))?;
    match doc.get("schema_version").and_then(Item::as_integer) {
        Some(SCHEMA) => Ok(doc),
        other => Err(format!(
            "versão do config.toml do OpenLogi não suportada ({}; esperada {SCHEMA}). Nada foi alterado.",
            other.map_or("ausente".to_string(), |v| v.to_string())
        )),
    }
}

fn get<'a>(item: Option<&'a Item>, key: &str) -> Option<&'a Item> {
    item?.as_table_like()?.get(key)
}

fn walk<'a>(mut item: Option<&'a Item>, keys: &[&str]) -> Option<&'a Item> {
    for k in keys {
        item = get(item, k);
    }
    item
}

fn str_of<'a>(item: Option<&'a Item>, key: &str) -> Option<&'a str> {
    get(item, key)?.as_str()
}

/// Texto curto para uma ação ou associação.
pub fn describe(item: &Item) -> String {
    if let Some(s) = item.as_str() {
        return s.to_string();
    }
    let Some(t) = item.as_table_like() else {
        return "ação desconhecida".into();
    };
    if DIRECTIONS.iter().any(|d| t.contains_key(d)) {
        return "gestos".into();
    }
    if t.contains_key("short") {
        return "toque curto/longo".into();
    }
    if t.contains_key("wheel") {
        return "clique + rolagem".into();
    }
    match t.iter().next() {
        Some((k, v)) => {
            let what = match k {
                "CustomShortcut" => "atalho",
                "HoldShortcut" => "segurar",
                "RunShellCommand" => "comando",
                "OpenApplication" => "abrir",
                "TypeText" => "digitar",
                other => other,
            };
            match v.as_str() {
                Some(s) => format!("{what} {s}"),
                None => what.to_string(),
            }
        }
        None => "vazio".into(),
    }
}

fn describe_slot(entry: &Item) -> String {
    let action = get(Some(entry), "action").map_or("vazio".into(), describe);
    match str_of(Some(entry), "label") {
        Some(label) => format!("{label} ({action})"),
        None => action,
    }
}

/// A ação é o nosso atalho (instantâneo no anel, segurado no botão)?
fn is_ours(item: Option<&Item>, variant: &str, shortcut: &str) -> bool {
    item.and_then(Item::as_table_like)
        .is_some_and(|t| t.len() == 1 && t.get(variant).and_then(Item::as_str) == Some(shortcut))
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub target: Target,
    pub current: String,
    pub ours: bool,
}

#[derive(Debug, Clone)]
pub struct Device {
    pub key: String,
    pub name: String,
    pub buttons: Vec<Entry>,
    pub slots: Vec<Entry>,
    /// Problemas que impedem ou limitam o Anel.
    pub warnings: Vec<String>,
}

/// Perfis de anel por aplicativo que substituem o padrão e não têm o atalho.
pub fn apps_without_shortcut(doc: &DocumentMut, device: &str, shortcut: &str) -> Vec<String> {
    let per_app = walk(
        Some(doc.as_item()),
        &["devices", device, "action_ring", "per_app"],
    );
    let Some(per_app) = per_app.and_then(Item::as_table_like) else {
        return Vec::new();
    };
    per_app
        .iter()
        .filter(|(_, layout)| {
            let slots = get(Some(layout), "slots").and_then(Item::as_table_like);
            !slots.is_some_and(|s| {
                s.iter()
                    .any(|(_, e)| is_ours(get(Some(e), "action"), "CustomShortcut", shortcut))
            })
        })
        .map(|(app, _)| app.to_string())
        .collect()
}

fn mentions(item: &Item, needle: &str) -> bool {
    item.as_str() == Some(needle)
        || item
            .as_table_like()
            .is_some_and(|t| t.iter().any(|(_, v)| mentions(v, needle)))
}

pub fn devices(doc: &DocumentMut, shortcut: &str) -> Vec<Device> {
    let Some(all) = doc.get("devices").and_then(Item::as_table_like) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, dev) in all.iter() {
        let identity = get(Some(dev), "identity");
        let kind = str_of(identity, "kind");
        let looks_like_mouse = kind == Some("mouse")
            || kind == Some("trackball")
            || (kind.is_none() && get(Some(dev), "action_ring").is_some());
        if !looks_like_mouse {
            continue;
        }
        let name = str_of(Some(dev), "custom_name")
            .or_else(|| str_of(identity, "display_name"))
            .unwrap_or(key)
            .to_string();
        let haptic = walk(identity, &["capabilities", "haptic_panel"])
            .and_then(Item::as_bool)
            .unwrap_or(false);
        let bindings = get(Some(dev), "bindings");
        let buttons = BUTTONS
            .iter()
            .filter(|(id, _)| *id != "HapticPanel" || haptic)
            .map(|&(id, _)| {
                let now = get(bindings, id);
                Entry {
                    target: Target::Button(id),
                    current: now.map_or_else(|| "padrão do OpenLogi".into(), describe),
                    ours: is_ours(now, "HoldShortcut", shortcut),
                }
            })
            .collect();
        let layout = walk(Some(dev), &["action_ring", "default"]);
        let slots = SLOTS
            .iter()
            .map(|&(id, _, factory)| {
                let entry = walk(layout, &["slots", id]);
                Entry {
                    target: Target::Slot(id),
                    current: match entry {
                        Some(e) => describe_slot(e),
                        None if layout.is_none() => format!("{factory}, padrão"),
                        None => "vazio".into(),
                    },
                    ours: is_ours(walk(entry, &["action"]), "CustomShortcut", shortcut),
                }
            })
            .collect();
        let mut warnings = Vec::new();
        if walk(Some(dev), &["action_ring", "enabled"]).and_then(Item::as_bool) == Some(false) {
            warnings.push("O Anel de ações está desativado neste mouse no OpenLogi.".into());
        }
        if !["bindings", "per_app_bindings"]
            .iter()
            .any(|k| get(Some(dev), k).is_some_and(|b| mentions(b, "ShowActionsRing")))
            && !haptic
        {
            warnings.push("Nenhum botão abre o Anel de ações; configure um no OpenLogi.".into());
        }
        let missing = apps_without_shortcut(doc, key, shortcut);
        if !missing.is_empty() {
            warnings.push(format!(
                "Estes aplicativos têm anel próprio, que substitui o padrão e não tem o Ditado: {}.",
                missing.join(", ")
            ));
        }
        out.push(Device {
            key: key.to_string(),
            name,
            buttons,
            slots,
            warnings,
        });
    }
    out
}

/// Subtabela `key` de `parent`, criada se preciso (no estilo do pai).
fn child<'a>(
    parent: &'a mut dyn TableLike,
    inline: bool,
    key: &str,
) -> Result<(&'a mut Item, bool), String> {
    if !parent.contains_key(key) {
        let new = if inline {
            value(InlineTable::new())
        } else {
            let mut t = Table::new();
            t.set_implicit(true);
            Item::Table(t)
        };
        parent.insert(key, new);
    }
    let item = parent.get_mut(key).ok_or("estrutura inesperada")?;
    let inline = item.is_inline_table();
    Ok((item, inline))
}

/// Tabela no caminho `keys`, criando o que faltar.
fn table_at<'a>(
    doc: &'a mut DocumentMut,
    keys: &[&str],
) -> Result<(&'a mut dyn TableLike, bool), String> {
    let mut table: &mut dyn TableLike = doc.as_table_mut();
    let mut inline = false;
    for k in keys {
        let (item, is_inline) = child(table, inline, k)?;
        inline = is_inline;
        table = item
            .as_table_like_mut()
            .ok_or_else(|| format!("\"{k}\" não é uma tabela no config.toml do OpenLogi"))?;
    }
    Ok((table, inline))
}

/// Troca o valor de uma chave mantendo comentários e espaços em volta.
fn set(table: &mut dyn TableLike, key: &str, mut new: Value) {
    match table.get_mut(key) {
        Some(Item::Value(old)) => {
            *new.decor_mut() = old.decor().clone();
            *old = new;
        }
        Some(item) => *item = Item::Value(new),
        None => {
            table.insert(key, Item::Value(new));
        }
    }
}

fn shortcut_value(variant: &str, shortcut: &str) -> Value {
    let mut t = InlineTable::new();
    t.insert(variant, shortcut.into());
    Value::InlineTable(t)
}

/// `item` como TOML de uma linha, para guardar na nossa configuração.
fn save_item(item: &Item) -> Result<String, String> {
    let mut v = item
        .clone()
        .into_value()
        .map_err(|_| "não foi possível guardar o valor anterior".to_string())?;
    if let Value::InlineTable(t) = &mut v {
        t.fmt();
    }
    v.decor_mut().clear();
    let mut doc = DocumentMut::new();
    doc.insert("v", Item::Value(v));
    Ok(doc.to_string())
}

fn load_item(saved: &str) -> Result<Value, String> {
    let doc: DocumentMut = saved
        .parse()
        .map_err(|_| "valor anterior guardado é inválido")?;
    doc.get("v")
        .and_then(Item::as_value)
        .cloned()
        .ok_or_else(|| "valor anterior guardado é inválido".to_string())
}

fn factory_entry(action: &str) -> Table {
    let mut t = Table::new();
    t.insert("action", value(action));
    t
}

#[derive(Debug)]
pub struct Change {
    /// O que estava no lugar, para mostrar ao usuário.
    pub replaced: String,
    pub previous: Option<String>,
    pub created_ring: bool,
}

/// Edita `doc` para o alvo acionar o Ditado. `None` se já aciona.
pub fn link(
    doc: &mut DocumentMut,
    device: &str,
    target: Target,
    shortcut: &str,
) -> Result<Option<Change>, String> {
    if walk(Some(doc.as_item()), &["devices", device]).is_none() {
        return Err(format!(
            "o dispositivo {device} não está no config.toml do OpenLogi"
        ));
    }
    match target {
        Target::Button(id) => {
            let now = walk(Some(doc.as_item()), &["devices", device, "bindings", id]);
            if is_ours(now, "HoldShortcut", shortcut) {
                return Ok(None);
            }
            // Uma tabela de direções (ou o botão de gestos sem nada) é "modo gestos": o valor
            // único sai dele; o mapa antigo fica guardado para "Remover".
            let gestures = now.map_or(id == "GestureButton", |i| describe(i) == "gestos");
            let mut replaced = now.map_or_else(|| "a função padrão".to_string(), describe);
            if gestures {
                replaced = "os gestos deste botão".into();
            }
            if now.is_some_and(|i| mentions(i, "ShowActionsRing")) {
                replaced.push_str(" — é o botão que abre o Anel de ações!");
            }
            let previous = now.map(save_item).transpose()?;
            let (bindings, _) = table_at(doc, &["devices", device, "bindings"])?;
            set(bindings, id, shortcut_value("HoldShortcut", shortcut));
            Ok(Some(Change {
                replaced,
                previous,
                created_ring: false,
            }))
        }
        Target::Slot(id) => {
            let layout = walk(
                Some(doc.as_item()),
                &["devices", device, "action_ring", "default"],
            );
            let created_ring = layout.is_none();
            let now = walk(layout, &["slots", id]);
            if is_ours(walk(now, &["action"]), "CustomShortcut", shortcut) {
                return Ok(None);
            }
            let factory = SLOTS.iter().find(|s| s.0 == id).map_or("", |s| s.2);
            let replaced = match now {
                Some(e) => describe_slot(e),
                None if created_ring => format!("{factory} (padrão do anel)"),
                None => "nada (espaço vazio)".into(),
            };
            let previous = match now {
                Some(e) => Some(save_item(e)?),
                None if created_ring => Some(save_item(&Item::Table(factory_entry(factory)))?),
                None => None,
            };
            let (slots, inline) =
                table_at(doc, &["devices", device, "action_ring", "default", "slots"])?;
            // Sem anel escrito, o OpenLogi usa o de fábrica; ao escrever, os outros sete precisam ir junto.
            if created_ring {
                for (other, _, action) in SLOTS {
                    if other != id {
                        let entry = factory_entry(action);
                        let item = if inline {
                            value(entry.into_inline_table())
                        } else {
                            Item::Table(entry)
                        };
                        slots.insert(other, item);
                    }
                }
            }
            if !slots.contains_key(id) {
                let new = if inline {
                    value(InlineTable::new())
                } else {
                    Item::Table(Table::new())
                };
                slots.insert(id, new);
            }
            let entry = slots
                .get_mut(id)
                .and_then(Item::as_table_like_mut)
                .ok_or("espaço do anel em formato inesperado")?;
            // `action` pode ser uma subtabela própria: sai inteira antes de entrar o valor.
            if entry.get("action").is_some_and(|a| !a.is_value()) {
                entry.remove("action");
            }
            set(entry, "action", shortcut_value("CustomShortcut", shortcut));
            set(entry, "icon", ICON.into());
            set(entry, "label", LABEL.into());
            Ok(Some(Change {
                replaced,
                previous,
                created_ring,
            }))
        }
    }
}

/// Desfaz um vínculo. `false` se o valor atual já não é o nosso (nada é tocado).
pub fn unlink(doc: &mut DocumentMut, record: &Link) -> Result<bool, String> {
    let target = Target::from_link(record).ok_or("vínculo guardado desconhecido")?;
    let device = record.dispositivo.as_str();
    let previous = record.anterior.as_deref().map(load_item).transpose()?;
    let ours = match target {
        Target::Button(id) => is_ours(
            walk(Some(doc.as_item()), &["devices", device, "bindings", id]),
            "HoldShortcut",
            &record.atalho,
        ),
        Target::Slot(id) => is_ours(
            walk(
                Some(doc.as_item()),
                &[
                    "devices",
                    device,
                    "action_ring",
                    "default",
                    "slots",
                    id,
                    "action",
                ],
            ),
            "CustomShortcut",
            &record.atalho,
        ),
    };
    if !ours {
        return Ok(false);
    }
    match target {
        Target::Button(id) => {
            let (bindings, _) = table_at(doc, &["devices", device, "bindings"])?;
            match previous {
                Some(v) => set(bindings, id, v),
                None => {
                    bindings.remove(id);
                }
            }
            if bindings.is_empty() {
                let (dev, _) = table_at(doc, &["devices", device])?;
                dev.remove("bindings");
            }
        }
        Target::Slot(id) => {
            let (slots, inline) =
                table_at(doc, &["devices", device, "action_ring", "default", "slots"])?;
            match previous {
                Some(Value::InlineTable(t)) if !inline => {
                    // volta como tabela, no lugar da que editamos
                    let entry = slots
                        .get_mut(id)
                        .and_then(Item::as_table_like_mut)
                        .ok_or("espaço do anel em formato inesperado")?;
                    for k in ["action", "icon", "label"] {
                        if !t.contains_key(k) {
                            entry.remove(k);
                        }
                    }
                    for (k, v) in t.iter() {
                        let mut v = v.clone();
                        v.decor_mut().clear();
                        set(entry, k, v);
                    }
                }
                Some(v) => set(slots, id, v),
                None => {
                    slots.remove(id);
                }
            }
            if record.criou_anel {
                let factory = slots.len() == SLOTS.len()
                    && SLOTS.iter().all(|(slot, _, action)| {
                        slots
                            .get(slot)
                            .and_then(Item::as_table_like)
                            .is_some_and(|e| {
                                e.len() == 1
                                    && e.get("action").and_then(Item::as_str) == Some(*action)
                            })
                    });
                if factory {
                    let (ring, _) = table_at(doc, &["devices", device, "action_ring"])?;
                    ring.remove("default");
                    if ring.is_empty() {
                        let (dev, _) = table_at(doc, &["devices", device])?;
                        dev.remove("action_ring");
                    }
                }
            }
        }
    }
    Ok(true)
}

pub fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path)
        .map_err(|e| format!("não foi possível ler {}: {e}", path.display()))
}

/// Grava `new` se o arquivo ainda for `original`, sob o `config.toml.lock` do OpenLogi,
/// com backup datado e troca atômica. Devolve o caminho do backup.
pub fn write(path: &Path, original: &str, new: &str) -> Result<PathBuf, String> {
    let target = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
    let mut lock_path = target.clone().into_os_string();
    lock_path.push(".lock");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("não foi possível abrir o bloqueio do OpenLogi: {e}"))?;
    lock.try_lock()
        .map_err(|_| "o OpenLogi está gravando a configuração agora; tente de novo".to_string())?;
    if read(&target)? != original {
        return Err("o config.toml do OpenLogi mudou enquanto era editado; tente de novo".into());
    }
    let name = target
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let stamp = crate::util::timestamp();
    let mut backup = target.with_file_name(format!("{name}.ditado-{stamp}.bak"));
    for n in 2.. {
        if !backup.exists() {
            break;
        }
        backup = target.with_file_name(format!("{name}.ditado-{stamp}-{n}.bak"));
    }
    std::fs::write(&backup, original).map_err(|e| format!("falha no backup: {e}"))?;
    let tmp = target.with_file_name(format!("{name}.ditado-tmp"));
    std::fs::write(&tmp, new)
        .and_then(|()| std::fs::rename(&tmp, &target))
        .map_err(|e| format!("falha ao gravar: {e}"))?;
    Ok(backup)
}

/// Vincula e registra o valor anterior. Devolve a mensagem para o usuário.
pub fn do_link(device: &str, target: Target) -> Result<String, String> {
    let config_path = path();
    let (cfg, _) = crate::config::load();
    let shortcut = cfg.atalho_openlogi.clone();
    let source = read(&config_path)?;
    let mut doc = parse(&source)?;
    let Some(change) = link(&mut doc, device, target, &shortcut)? else {
        return Ok(format!(
            "Já estava vinculado: {} aciona o Ditado.",
            target.describe()
        ));
    };
    let file = config_path.to_string_lossy().into_owned();
    let record = Link {
        arquivo: file.clone(),
        dispositivo: device.to_string(),
        tipo: target.kind().into(),
        alvo: target.id().into(),
        atalho: shortcut.clone(),
        anterior: change.previous,
        criou_anel: change.created_ring,
    };
    // Guarda o valor anterior antes de mexer no OpenLogi: melhor sobrar um registro que faltar.
    crate::config::update(|c| {
        c.vinculos_openlogi.retain(|l| {
            !(l.arquivo == file
                && l.dispositivo == device
                && l.tipo == record.tipo
                && l.alvo == record.alvo)
        });
        c.vinculos_openlogi.push(record);
    })?;
    write(&config_path, &source, &doc.to_string())?;
    let mut message = format!(
        "Pronto: {} agora aciona o Ditado ({shortcut}). Substituído: {}.",
        target.describe(),
        change.replaced
    );
    if matches!(target, Target::Slot(_)) {
        let missing = apps_without_shortcut(&doc, device, &shortcut);
        if !missing.is_empty() {
            message.push_str(&format!(
                "\n\nAtenção: {} têm anel próprio, que substitui o padrão e não tem o Ditado.",
                missing.join(", ")
            ));
        }
    } else if walk(
        Some(doc.as_item()),
        &["devices", device, "per_app_bindings"],
    )
    .and_then(Item::as_table_like)
    .is_some_and(|t| t.iter().any(|(_, m)| get(Some(m), target.id()).is_some()))
    {
        message.push_str(
            "\n\nAtenção: algum perfil por aplicativo redefine este botão e tem prioridade.",
        );
    }
    message.push_str("\n\n");
    message.push_str(&crate::openlogi_apply::apply(&doc));
    Ok(message)
}

/// Restaura os vínculos que combinam com o filtro (todos, se `None`).
pub fn do_unlink(only: Option<Target>) -> Result<String, String> {
    let config_path = path();
    let file = config_path.to_string_lossy().into_owned();
    let (cfg, _) = crate::config::load();
    let matches =
        |l: &Link| l.arquivo == file && only.is_none_or(|t| l.tipo == t.kind() && l.alvo == t.id());
    let records: Vec<Link> = cfg
        .vinculos_openlogi
        .iter()
        .filter(|l| matches(l))
        .cloned()
        .collect();
    if records.is_empty() {
        return Ok("Não há nada vinculado pelo Ditado para remover.".into());
    }
    let source = read(&config_path)?;
    let mut doc = parse(&source)?;
    let mut lines = Vec::new();
    let mut changed = false;
    // Do mais novo para o mais antigo: o que criou o anel é desfeito por último.
    for record in records.iter().rev() {
        let what = Target::from_link(record).map_or_else(|| record.alvo.clone(), Target::describe);
        if unlink(&mut doc, record)? {
            changed = true;
            lines.push(format!("Restaurado: {what}."));
        } else {
            lines.push(format!("Não alterado: {what} já não aponta para o Ditado."));
        }
    }
    if changed {
        write(&config_path, &source, &doc.to_string())?;
    }
    crate::config::update(|c| c.vinculos_openlogi.retain(|l| !matches(l)))?;
    if changed {
        lines.push(String::new());
        lines.push(crate::openlogi_apply::apply(&doc));
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
pub(crate) mod tests;
