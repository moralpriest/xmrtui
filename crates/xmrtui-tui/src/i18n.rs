//! Lightweight runtime internationalization for xmrtui.
//!
//! Reads the active language through an `AtomicUsize` on every draw (matching
//! `theme.rs`), so `/lang <code|name>` re-labels the running TUI immediately.

use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En = 0,
    Es = 1,
    Fr = 2,
    De = 3,
    Pt = 4,
    Ru = 5,
    Zh = 6,
    Ja = 7,
}

pub const ALL: &[Lang] = &[
    Lang::En,
    Lang::Es,
    Lang::Fr,
    Lang::De,
    Lang::Pt,
    Lang::Ru,
    Lang::Zh,
    Lang::Ja,
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Es => "es",
            Lang::Fr => "fr",
            Lang::De => "de",
            Lang::Pt => "pt",
            Lang::Ru => "ru",
            Lang::Zh => "zh",
            Lang::Ja => "ja",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::Es => "Español",
            Lang::Fr => "Français",
            Lang::De => "Deutsch",
            Lang::Pt => "Português",
            Lang::Ru => "Русский",
            Lang::Zh => "中文",
            Lang::Ja => "日本語",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "en" | "english" => Some(Lang::En),
            "es" | "spanish" | "español" | "espanol" => Some(Lang::Es),
            "fr" | "french" | "français" | "francais" => Some(Lang::Fr),
            "de" | "german" | "deutsch" => Some(Lang::De),
            "pt" | "portuguese" | "português" | "portugues" => Some(Lang::Pt),
            "ru" | "russian" | "русский" => Some(Lang::Ru),
            "zh" | "cn" | "chinese" | "中文" => Some(Lang::Zh),
            "ja" | "jp" | "japanese" | "日本語" => Some(Lang::Ja),
            _ => None,
        }
    }
}

pub fn current() -> Lang {
    let idx = CURRENT.load(Ordering::Relaxed);
    ALL.get(idx).copied().unwrap_or(Lang::En)
}

pub fn set(lang: Lang) {
    CURRENT.store(lang as usize, Ordering::Relaxed);
}

fn lang_file() -> Option<std::path::PathBuf> {
    let home = xmrtui_core::home_dir()?;
    Some(home.join(".xmrtui").join("lang"))
}

/// Load the saved UI language from `~/.xmrtui/lang` if present.
pub fn load_saved() {
    let Some(path) = lang_file() else {
        return;
    };
    if let Ok(raw) = std::fs::read_to_string(path) {
        if let Some(lang) = Lang::parse(&raw) {
            set(lang);
        }
    }
}

/// Persist the current UI language to `~/.xmrtui/lang`.
pub fn save_current() {
    let Some(path) = lang_file() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, format!("{}\n", current().code()));
}

/// Look up a UI string in the currently active language.
pub fn t(key: &str) -> &'static str {
    t_for(current(), key)
}

/// The same lookup for an explicit language, so tests never have to move
/// the process-global setting other tests are drawing with.
pub(crate) fn t_for(lang: Lang, key: &str) -> &'static str {
    match (lang, key) {
        // Tabs
        (Lang::En, "tab.wallet") => "Wallet",
        (Lang::Es, "tab.wallet") => "Cartera",
        (Lang::Fr, "tab.wallet") => "Portefeuille",
        (Lang::De, "tab.wallet") => "Wallet",
        (Lang::Pt, "tab.wallet") => "Carteira",
        (Lang::Ru, "tab.wallet") => "Кошелёк",
        (Lang::Zh, "tab.wallet") => "钱包",
        (Lang::Ja, "tab.wallet") => "ウォレット",

        (Lang::En, "tab.send") => "Send",
        (Lang::Es, "tab.send") => "Enviar",
        (Lang::Fr, "tab.send") => "Envoyer",
        (Lang::De, "tab.send") => "Senden",
        (Lang::Pt, "tab.send") => "Enviar",
        (Lang::Ru, "tab.send") => "Отправить",
        (Lang::Zh, "tab.send") => "发送",
        (Lang::Ja, "tab.send") => "送金",

        (Lang::En, "tab.receive") => "Receive",
        (Lang::Es, "tab.receive") => "Recibir",
        (Lang::Fr, "tab.receive") => "Recevoir",
        (Lang::De, "tab.receive") => "Empfangen",
        (Lang::Pt, "tab.receive") => "Receber",
        (Lang::Ru, "tab.receive") => "Получить",
        (Lang::Zh, "tab.receive") => "接收",
        (Lang::Ja, "tab.receive") => "受取",

        (Lang::En, "tab.swap") => "Swap",
        (Lang::Es, "tab.swap") => "Intercambiar",
        (Lang::Fr, "tab.swap") => "Échanger",
        (Lang::De, "tab.swap") => "Tauschen",
        (Lang::Pt, "tab.swap") => "Trocar",
        (Lang::Ru, "tab.swap") => "Обмен",
        (Lang::Zh, "tab.swap") => "兑换",
        (Lang::Ja, "tab.swap") => "スワップ",

        (Lang::En, "tab.outputs") => "Outputs",
        (Lang::Es, "tab.outputs") => "Salidas",
        (Lang::Fr, "tab.outputs") => "Sorties",
        (Lang::De, "tab.outputs") => "Ausgaben",
        (Lang::Pt, "tab.outputs") => "Saídas",
        (Lang::Ru, "tab.outputs") => "Выходы",
        (Lang::Zh, "tab.outputs") => "输出",
        (Lang::Ja, "tab.outputs") => "出力",

        (Lang::En, "tab.node") => "Node",
        (Lang::Es, "tab.node") => "Nodo",
        (Lang::Fr, "tab.node") => "Nœud",
        (Lang::De, "tab.node") => "Knoten",
        (Lang::Pt, "tab.node") => "Nó",
        (Lang::Ru, "tab.node") => "Узел",
        (Lang::Zh, "tab.node") => "节点",
        (Lang::Ja, "tab.node") => "ノード",

        (Lang::En, "tab.local") => "Local",
        (Lang::Es, "tab.local") => "Local",
        (Lang::Fr, "tab.local") => "Local",
        (Lang::De, "tab.local") => "Lokal",
        (Lang::Pt, "tab.local") => "Local",
        (Lang::Ru, "tab.local") => "Локальный",
        (Lang::Zh, "tab.local") => "本地",
        (Lang::Ja, "tab.local") => "ローカル",

        (Lang::En, "tab.miner") => "Miner",
        (Lang::Es, "tab.miner") => "Minero",
        (Lang::Fr, "tab.miner") => "Mineur",
        (Lang::De, "tab.miner") => "Miner",
        (Lang::Pt, "tab.miner") => "Minerador",
        (Lang::Ru, "tab.miner") => "Майнер",
        (Lang::Zh, "tab.miner") => "挖矿",
        (Lang::Ja, "tab.miner") => "マイナー",

        // Card titles
        (Lang::En, "card.wallet") => "wallet",
        (Lang::Es, "card.wallet") => "cartera",
        (Lang::Fr, "card.wallet") => "portefeuille",
        (Lang::De, "card.wallet") => "wallet",
        (Lang::Pt, "card.wallet") => "carteira",
        (Lang::Ru, "card.wallet") => "кошелёк",
        (Lang::Zh, "card.wallet") => "钱包",
        (Lang::Ja, "card.wallet") => "ウォレット",

        (Lang::En, "card.address") => "address",
        (Lang::Es, "card.address") => "dirección",
        (Lang::Fr, "card.address") => "adresse",
        (Lang::De, "card.address") => "adresse",
        (Lang::Pt, "card.address") => "endereço",
        (Lang::Ru, "card.address") => "адрес",
        (Lang::Zh, "card.address") => "地址",
        (Lang::Ja, "card.address") => "アドレス",

        (Lang::En, "card.activity") => "activity",
        (Lang::Es, "card.activity") => "actividad",
        (Lang::Fr, "card.activity") => "activité",
        (Lang::De, "card.activity") => "aktivität",
        (Lang::Pt, "card.activity") => "atividade",
        (Lang::Ru, "card.activity") => "история",
        (Lang::Zh, "card.activity") => "交易记录",
        (Lang::Ja, "card.activity") => "履歴",

        (Lang::En, "card.send") => "send",
        (Lang::Es, "card.send") => "enviar",
        (Lang::Fr, "card.send") => "envoyer",
        (Lang::De, "card.send") => "senden",
        (Lang::Pt, "card.send") => "enviar",
        (Lang::Ru, "card.send") => "отправить",
        (Lang::Zh, "card.send") => "发送",
        (Lang::Ja, "card.send") => "送金",

        (Lang::En, "card.receive") => "receive",
        (Lang::Es, "card.receive") => "recibir",
        (Lang::Fr, "card.receive") => "recevoir",
        (Lang::De, "card.receive") => "empfangen",
        (Lang::Pt, "card.receive") => "receber",
        (Lang::Ru, "card.receive") => "получить",
        (Lang::Zh, "card.receive") => "接收",
        (Lang::Ja, "card.receive") => "受取",

        (Lang::En, "card.swap") => "swap",
        (Lang::Es, "card.swap") => "intercambiar",
        (Lang::Fr, "card.swap") => "échanger",
        (Lang::De, "card.swap") => "tauschen",
        (Lang::Pt, "card.swap") => "trocar",
        (Lang::Ru, "card.swap") => "обмен",
        (Lang::Zh, "card.swap") => "兑换",
        (Lang::Ja, "card.swap") => "スワップ",

        (Lang::En, "card.outputs") => "outputs",
        (Lang::Es, "card.outputs") => "salidas",
        (Lang::Fr, "card.outputs") => "sorties",
        (Lang::De, "card.outputs") => "ausgaben",
        (Lang::Pt, "card.outputs") => "saídas",
        (Lang::Ru, "card.outputs") => "выходы",
        (Lang::Zh, "card.outputs") => "输出",
        (Lang::Ja, "card.outputs") => "出力",

        (Lang::En, "card.node") => "node",
        (Lang::Es, "card.node") => "nodo",
        (Lang::Fr, "card.node") => "nœud",
        (Lang::De, "card.node") => "knoten",
        (Lang::Pt, "card.node") => "nó",
        (Lang::Ru, "card.node") => "узел",
        (Lang::Zh, "card.node") => "节点",
        (Lang::Ja, "card.node") => "ノード",

        (Lang::En, "card.miner") => "miner",
        (Lang::Es, "card.miner") => "minero",
        (Lang::Fr, "card.miner") => "mineur",
        (Lang::De, "card.miner") => "miner",
        (Lang::Pt, "card.miner") => "minerador",
        (Lang::Ru, "card.miner") => "майнер",
        (Lang::Zh, "card.miner") => "挖矿",
        (Lang::Ja, "card.miner") => "マイナー",

        (Lang::En, "card.language") => "language",
        (Lang::Es, "card.language") => "idioma",
        (Lang::Fr, "card.language") => "langue",
        (Lang::De, "card.language") => "sprache",
        (Lang::Pt, "card.language") => "idioma",
        (Lang::Ru, "card.language") => "язык",
        (Lang::Zh, "card.language") => "语言",
        (Lang::Ja, "card.language") => "言語",

        (Lang::En, "card.themes") => "themes",
        (Lang::Es, "card.themes") => "temas",
        (Lang::Fr, "card.themes") => "thèmes",
        (Lang::De, "card.themes") => "themen",
        (Lang::Pt, "card.themes") => "temas",
        (Lang::Ru, "card.themes") => "темы",
        (Lang::Zh, "card.themes") => "主题",
        (Lang::Ja, "card.themes") => "テーマ",

        (Lang::En, "card.fee") => "fee",
        (Lang::Es, "card.fee") => "comisión",
        (Lang::Fr, "card.fee") => "frais",
        (Lang::De, "card.fee") => "Gebühr",
        (Lang::Pt, "card.fee") => "taxa",
        (Lang::Ru, "card.fee") => "комиссия",
        (Lang::Zh, "card.fee") => "手续费",
        (Lang::Ja, "card.fee") => "手数料",

        (Lang::En, "card.network") => "network",
        (Lang::Es, "card.network") => "red",
        (Lang::Fr, "card.network") => "réseau",
        (Lang::De, "card.network") => "Netz",
        (Lang::Pt, "card.network") => "rede",
        (Lang::Ru, "card.network") => "сеть",
        (Lang::Zh, "card.network") => "网络",
        (Lang::Ja, "card.network") => "ネットワーク",

        // Hero & status
        (Lang::En, "hero.available") => "Available balance",
        (Lang::Es, "hero.available") => "Saldo disponible",
        (Lang::Fr, "hero.available") => "Solde disponible",
        (Lang::De, "hero.available") => "Verfügbares Guthaben",
        (Lang::Pt, "hero.available") => "Saldo disponível",
        (Lang::Ru, "hero.available") => "Доступный баланс",
        (Lang::Zh, "hero.available") => "可用余额",
        (Lang::Ja, "hero.available") => "利用可能残高",

        (Lang::En, "hero.unlocked") => "unlocked ",
        (Lang::Es, "hero.unlocked") => "desbloqueado ",
        (Lang::Fr, "hero.unlocked") => "débloqué ",
        (Lang::De, "hero.unlocked") => "entsperrt ",
        (Lang::Pt, "hero.unlocked") => "desbloqueado ",
        (Lang::Ru, "hero.unlocked") => "доступно ",
        (Lang::Zh, "hero.unlocked") => "已解锁 ",
        (Lang::Ja, "hero.unlocked") => "利用可能 ",

        (Lang::En, "status.up_to_date") => "up to date",
        (Lang::Es, "status.up_to_date") => "actualizado",
        (Lang::Fr, "status.up_to_date") => "à jour",
        (Lang::De, "status.up_to_date") => "aktuell",
        (Lang::Pt, "status.up_to_date") => "atualizado",
        (Lang::Ru, "status.up_to_date") => "синхронизирован",
        (Lang::Zh, "status.up_to_date") => "已同步",
        (Lang::Ja, "status.up_to_date") => "同期済み",

        (Lang::En, "status.syncing") => "syncing",
        (Lang::Es, "status.syncing") => "sincronizando",
        (Lang::Fr, "status.syncing") => "synchronisation",
        (Lang::De, "status.syncing") => "synchronisiert",
        (Lang::Pt, "status.syncing") => "sincronizando",
        (Lang::Ru, "status.syncing") => "синхронизация",
        (Lang::Zh, "status.syncing") => "同步中",
        (Lang::Ja, "status.syncing") => "同期中",

        (Lang::En, "status.connecting") => "connecting",
        (Lang::Es, "status.connecting") => "conectando",
        (Lang::Fr, "status.connecting") => "connexion",
        (Lang::De, "status.connecting") => "verbindet",
        (Lang::Pt, "status.connecting") => "conectando",
        (Lang::Ru, "status.connecting") => "подключение",
        (Lang::Zh, "status.connecting") => "连接中",
        (Lang::Ja, "status.connecting") => "接続中",

        (Lang::En, "status.offline") => "daemon offline",
        (Lang::Es, "status.offline") => "nodo desconectado",
        (Lang::Fr, "status.offline") => "nœud hors ligne",
        (Lang::De, "status.offline") => "Daemon offline",
        (Lang::Pt, "status.offline") => "nó offline",
        (Lang::Ru, "status.offline") => "узел недоступен",
        (Lang::Zh, "status.offline") => "节点离线",
        (Lang::Ja, "status.offline") => "ノードオフライン",

        (Lang::En, "status.no_daemon") => "no daemon",
        (Lang::Es, "status.no_daemon") => "sin nodo",
        (Lang::Fr, "status.no_daemon") => "aucun nœud",
        (Lang::De, "status.no_daemon") => "kein Daemon",
        (Lang::Pt, "status.no_daemon") => "sem nó",
        (Lang::Ru, "status.no_daemon") => "нет узла",
        (Lang::Zh, "status.no_daemon") => "无节点",
        (Lang::Ja, "status.no_daemon") => "ノード未設定",

        // Common form fields
        (Lang::En, "field.sell") => "sell",
        (Lang::Es, "field.sell") => "vender",
        (Lang::Fr, "field.sell") => "vendre",
        (Lang::De, "field.sell") => "verkaufen",
        (Lang::Pt, "field.sell") => "vender",
        (Lang::Ru, "field.sell") => "продать",
        (Lang::Zh, "field.sell") => "卖出",
        (Lang::Ja, "field.sell") => "売却",

        (Lang::En, "field.buy") => "buy",
        (Lang::Es, "field.buy") => "comprar",
        (Lang::Fr, "field.buy") => "acheter",
        (Lang::De, "field.buy") => "kaufen",
        (Lang::Pt, "field.buy") => "comprar",
        (Lang::Ru, "field.buy") => "купить",
        (Lang::Zh, "field.buy") => "买入",
        (Lang::Ja, "field.buy") => "購入",

        (Lang::En, "field.sell_amount") => "sell amount",
        (Lang::Es, "field.sell_amount") => "monto",
        (Lang::Fr, "field.sell_amount") => "montant",
        (Lang::De, "field.sell_amount") => "Betrag",
        (Lang::Pt, "field.sell_amount") => "valor",
        (Lang::Ru, "field.sell_amount") => "сумма",
        (Lang::Zh, "field.sell_amount") => "卖出数量",
        (Lang::Ja, "field.sell_amount") => "売却額",

        (Lang::En, "field.receive_to") => "receive to",
        (Lang::Es, "field.receive_to") => "recibir en",
        (Lang::Fr, "field.receive_to") => "recevoir sur",
        (Lang::De, "field.receive_to") => "empfangen an",
        (Lang::Pt, "field.receive_to") => "receber em",
        (Lang::Ru, "field.receive_to") => "получить на",
        (Lang::Zh, "field.receive_to") => "接收地址",
        (Lang::Ja, "field.receive_to") => "受取先",

        (Lang::En, "field.mode") => "mode",
        (Lang::Es, "field.mode") => "modo",
        (Lang::Fr, "field.mode") => "mode",
        (Lang::De, "field.mode") => "Modus",
        (Lang::Pt, "field.mode") => "modo",
        (Lang::Ru, "field.mode") => "режим",
        (Lang::Zh, "field.mode") => "模式",
        (Lang::Ja, "field.mode") => "モード",

        (Lang::En, "field.threads") => "threads",
        (Lang::Es, "field.threads") => "hilos",
        (Lang::Fr, "field.threads") => "threads",
        (Lang::De, "field.threads") => "Threads",
        (Lang::Pt, "field.threads") => "threads",
        (Lang::Ru, "field.threads") => "потоки",
        (Lang::Zh, "field.threads") => "线程",
        (Lang::Ja, "field.threads") => "スレッド",

        (Lang::En, "field.workers") => "workers",
        (Lang::Es, "field.workers") => "activos",
        (Lang::Fr, "field.workers") => "actifs",
        (Lang::De, "field.workers") => "Worker",
        (Lang::Pt, "field.workers") => "ativos",
        (Lang::Ru, "field.workers") => "воркеры",
        (Lang::Zh, "field.workers") => "工作线程",
        (Lang::Ja, "field.workers") => "ワーカー",

        (Lang::En, "field.dev_fee") => "dev fee",
        (Lang::Es, "field.dev_fee") => "comisión dev",
        (Lang::Fr, "field.dev_fee") => "frais dev",
        (Lang::De, "field.dev_fee") => "Dev-Gebühr",
        (Lang::Pt, "field.dev_fee") => "taxa dev",
        (Lang::Ru, "field.dev_fee") => "комиссия",
        (Lang::Zh, "field.dev_fee") => "开发费",
        (Lang::Ja, "field.dev_fee") => "開発手数料",

        (Lang::En, "field.height") => "height",
        (Lang::Es, "field.height") => "altura",
        (Lang::Fr, "field.height") => "hauteur",
        (Lang::De, "field.height") => "Höhe",
        (Lang::Pt, "field.height") => "altura",
        (Lang::Ru, "field.height") => "высота",
        (Lang::Zh, "field.height") => "高度",
        (Lang::Ja, "field.height") => "ブロック高",

        (Lang::En, "field.difficulty") => "difficulty",
        (Lang::Es, "field.difficulty") => "dificultad",
        (Lang::Fr, "field.difficulty") => "difficulté",
        (Lang::De, "field.difficulty") => "Schwierigkeit",
        (Lang::Pt, "field.difficulty") => "dificuldade",
        (Lang::Ru, "field.difficulty") => "сложность",
        (Lang::Zh, "field.difficulty") => "难度",
        (Lang::Ja, "field.difficulty") => "難易度",

        (Lang::En, "field.reward") => "reward",
        (Lang::Es, "field.reward") => "recompensa",
        (Lang::Fr, "field.reward") => "récompense",
        (Lang::De, "field.reward") => "Belohnung",
        (Lang::Pt, "field.reward") => "recompensa",
        (Lang::Ru, "field.reward") => "награда",
        (Lang::Zh, "field.reward") => "奖励",
        (Lang::Ja, "field.reward") => "報酬",

        _ => "",
    }
}

/// English source text → [es, fr, de, pt, ru, zh, ja].
///
/// English is the key, so a string without an entry falls back to the
/// English original instead of rendering an empty label.
const STRINGS: &[(&str, [&str; 7])] = &[
    // Connection and chain state.
    ("offline", ["desconectado", "hors ligne", "offline", "desconectado", "не в сети", "离线", "オフライン"]),
    ("connecting", ["conectando", "connexion", "verbindet", "conectando", "подключение", "连接中", "接続中"]),
    ("tip stale", ["cabeza desfasada", "tête obsolète", "Spitze veraltet", "topo desatualizado", "верхушка устарела", "顶端过期", "先端が古い"]),
    ("connected", ["conectado", "connecté", "verbunden", "conectado", "подключено", "已连接", "接続済み"]),
    ("synced", ["sincronizado", "synchronisé", "synchronisiert", "sincronizado", "синхронизировано", "已同步", "同期済み"]),
    ("syncing", ["sincronizando", "synchronisation", "synchronisiert", "sincronizando", "синхронизация", "同步中", "同期中"]),
    ("starting", ["iniciando", "démarrage", "startet", "iniciando", "запуск", "启动中", "起動中"]),
    ("ready", ["listo", "prêt", "bereit", "pronto", "готово", "就绪", "準備完了"]),
    ("up", ["activo", "actif", "läuft", "ativo", "работает", "运行中", "稼働中"]),
    ("stopped", ["detenido", "arrêté", "gestoppt", "parado", "остановлено", "已停止", "停止"]),
    ("on demand", ["bajo demanda", "à la demande", "auf Anfrage", "sob demanda", "по требованию", "按需", "オンデマンド"]),
    ("partial scan", ["escaneo parcial", "analyse partielle", "teilweiser Scan", "varredura parcial", "частичное сканирование", "部分扫描", "部分スキャン"]),
    ("checking tip", ["verificando cabeza", "vérification de la tête", "Spitze wird geprüft", "verificando topo", "проверка верхушки", "检查顶端", "先端を確認中"]),
    ("via tor", ["vía tor", "via tor", "über tor", "via tor", "через tor", "经由 tor", "tor 経由"]),
    ("tor only", ["solo tor", "tor uniquement", "nur tor", "só tor", "только tor", "仅 tor", "tor のみ"]),
    ("tor on", ["tor activo", "tor activé", "tor an", "tor ativo", "tor включён", "tor 已开启", "tor オン"]),
    ("waiting for a daemon", ["esperando un nodo", "en attente d'un nœud", "warte auf Daemon", "aguardando nó", "ожидание узла", "等待节点", "ノード待ち"]),
    ("stalled", ["detenido", "bloqué", "stockt", "parado", "застопорилось", "停滞", "停止中"]),
    ("a while", ["un rato", "un moment", "eine Weile", "um tempo", "некоторое время", "一段时间", "しばらく"]),
    ("not connected", ["sin conexión", "non connecté", "nicht verbunden", "não conectado", "не подключено", "未连接", "未接続"]),
    ("no daemon", ["sin nodo", "aucun nœud", "kein Daemon", "sem nó", "нет узла", "无节点", "ノードなし"]),
    ("no node", ["sin nodo", "aucun nœud", "kein Knoten", "sem nó", "нет узла", "无节点", "ノードなし"]),
    ("up to date", ["actualizado", "à jour", "aktuell", "atualizado", "актуально", "已同步", "最新"]),
    // Dashboard.
    ("your keys, your coins", ["tus llaves, tus monedas", "vos clés, vos pièces", "deine Schlüssel, deine Coins", "suas chaves, suas moedas", "ваши ключи — ваши монеты", "你的密钥，你的币", "鍵はあなたのもの"]),
    ("type / to create, restore or open a wallet", ["escribe / para crear, restaurar o abrir una cartera", "tapez / pour créer, restaurer ou ouvrir un portefeuille", "tippe / zum Erstellen, Wiederherstellen oder Öffnen", "digite / para criar, restaurar ou abrir uma carteira", "введите / чтобы создать, восстановить или открыть кошелёк", "输入 / 创建、恢复或打开钱包", "/ で作成・復元・オープン"]),
    ("pick a wallet, or type / for everything else", ["elige una cartera, o escribe / para todo lo demás", "choisissez un portefeuille, ou tapez / pour le reste", "wähle eine Wallet oder tippe / für alles andere", "escolha uma carteira, ou digite / para o resto", "выберите кошелёк или введите / для остального", "选择钱包，或输入 / 查看更多", "ウォレットを選ぶか / でその他"]),
    ("wallets", ["carteras", "portefeuilles", "Wallets", "carteiras", "кошельки", "钱包", "ウォレット"]),
    ("balance provisional — backfilling older history", ["saldo provisional — rellenando historial antiguo", "solde provisoire — historique ancien en cours", "Guthaben vorläufig — alte Historie wird nachgeladen", "saldo provisório — preenchendo histórico antigo", "баланс предварительный — догружается история", "余额暂定 — 正在补齐旧记录", "残高は暫定 — 過去履歴を補完中"]),
    ("no address yet", ["aún no hay dirección", "pas encore d'adresse", "noch keine Adresse", "ainda sem endereço", "адреса пока нет", "尚无地址", "アドレス未作成"]),
    ("no transactions yet", ["aún no hay transacciones", "pas encore de transactions", "noch keine Transaktionen", "ainda sem transações", "транзакций пока нет", "暂无交易", "取引はまだありません"]),
    ("nothing matches — esc clears the filter", ["nada coincide — esc limpia el filtro", "aucun résultat — esc efface le filtre", "nichts passt — esc löscht den Filter", "nada corresponde — esc limpa o filtro", "нет совпадений — esc сбрасывает фильтр", "无匹配 — esc 清除筛选", "一致なし — esc で解除"]),
    ("Recent activity", ["Actividad reciente", "Activité récente", "Letzte Aktivität", "Atividade recente", "Последние операции", "最近活动", "最近の履歴"]),
    ("+{} XMR received", ["+{} XMR recibidos", "+{} XMR reçus", "+{} XMR erhalten", "+{} XMR recebidos", "+{} XMR получено", "收到 +{} XMR", "+{} XMR 受取"]),
    ("waiting for the wallet to open", ["esperando que la cartera se abra", "en attente de l'ouverture du portefeuille", "warte auf das Öffnen der Wallet", "aguardando a carteira abrir", "ожидание открытия кошелька", "等待钱包打开", "ウォレットの起動待ち"]),
    // Shared table/label words.
    ("amount", ["importe", "montant", "Betrag", "valor", "сумма", "金额", "金額"]),
    ("amount XMR", ["importe XMR", "montant XMR", "Betrag XMR", "valor XMR", "сумма XMR", "金额 XMR", "金額 XMR"]),
    ("height", ["altura", "hauteur", "Höhe", "altura", "высота", "高度", "ブロック高"]),
    ("name", ["nombre", "nom", "Name", "nome", "имя", "名称", "名前"]),
    ("address", ["dirección", "adresse", "Adresse", "endereço", "адрес", "地址", "アドレス"]),
    ("state", ["estado", "état", "Status", "estado", "состояние", "状态", "状態"]),
    ("pick", ["elegir", "choisir", "wählen", "escolher", "выбрать", "选择", "選択"]),
    ("frozen", ["congelado", "gelé", "eingefroren", "congelado", "заморожено", "冻结", "凍結"]),
    ("pending", ["pendiente", "en attente", "ausstehend", "pendente", "ожидание", "待处理", "保留中"]),
    ("date", ["fecha", "date", "Datum", "data", "дата", "日期", "日付"]),
    ("fiat", ["fiat", "fiat", "Fiat", "fiat", "фиат", "法币", "法定通貨"]),
    ("hash", ["hash", "hash", "Hash", "hash", "хэш", "哈希", "ハッシュ"]),
    ("c copy", ["c copiar", "c copier", "c kopieren", "c copiar", "c копировать", "c 复制", "c コピー"]),
    // Transaction detail.
    ("Transaction", ["Transacción", "Transaction", "Transaktion", "Transação", "Транзакция", "交易", "取引"]),
    ("direction", ["dirección", "sens", "Richtung", "direção", "направление", "方向", "方向"]),
    ("incoming", ["entrante", "entrant", "eingehend", "recebida", "входящая", "收入", "受取"]),
    ("outgoing", ["saliente", "sortant", "ausgehend", "enviada", "исходящая", "支出", "送金"]),
    ("status", ["estado", "statut", "Status", "status", "статус", "状态", "状態"]),
    ("confirmations", ["confirmaciones", "confirmations", "Bestätigungen", "confirmações", "подтверждения", "确认数", "確認数"]),
    ("label", ["etiqueta", "libellé", "Bezeichnung", "rótulo", "метка", "标签", "ラベル"]),
    ("note", ["nota", "note", "Notiz", "nota", "заметка", "备注", "メモ"]),
    ("fee", ["comisión", "frais", "Gebühr", "taxa", "комиссия", "手续费", "手数料"]),
    ("to", ["para", "vers", "an", "para", "кому", "至", "宛先"]),
    ("from", ["de", "de", "von", "de", "от", "来自", "送信元"]),
    ("not on chain", ["no está en la cadena", "pas sur la chaîne", "nicht on-chain", "não está na rede", "не в блокчейне", "不在链上", "オンチェーンに無し"]),
    ("tx key", ["clave tx", "clé tx", "TX-Schlüssel", "chave tx", "ключ tx", "交易密钥", "tx キー"]),
    ("raw", ["crudo", "brut", "roh", "bruto", "сырой", "原始", "生データ"]),
    ("size", ["tamaño", "taille", "Größe", "tamanho", "размер", "大小", "サイズ"]),
    ("main", ["principal", "principal", "Haupt", "principal", "основной", "主地址", "メイン"]),
    ("unknown", ["desconocido", "inconnu", "unbekannt", "desconhecido", "неизвестно", "未知", "不明"]),
    // Send.
    ("recipients", ["destinatarios", "destinataires", "Empfänger", "destinatários", "получатели", "收款人", "受取人"]),
    ("total", ["total", "total", "Gesamt", "total", "итого", "合计", "合計"]),
    ("sweep", ["vaciar", "vider", "leeren", "esvaziar", "вывести", "清空", "全額送金"]),
    ("unlocked", ["disponible", "disponible", "verfügbar", "disponível", "доступно", "可用", "利用可能"]),
    ("picked", ["elegidos", "choisis", "gewählt", "escolhidos", "выбрано", "已选", "選択済み"]),
    ("change", ["cambio", "monnaie", "Wechselgeld", "troco", "сдача", "找零", "お釣り"]),
    ("inputs", ["entradas", "entrées", "Inputs", "entradas", "входы", "输入", "インプット"]),
    ("verify", ["verificar", "vérifier", "prüfen", "verificar", "проверить", "核对", "確認"]),
    ("valid", ["válida", "valide", "gültig", "válido", "верно", "有效", "有効"]),
    ("not a number", ["no es un número", "pas un nombre", "keine Zahl", "não é um número", "не число", "不是数字", "数値ではありません"]),
    ("zero", ["cero", "zéro", "null", "zero", "ноль", "零", "ゼロ"]),
    // Swap.
    ("sell", ["vender", "vendre", "verkaufen", "vender", "продать", "卖出", "売却"]),
    ("buy", ["comprar", "acheter", "kaufen", "comprar", "купить", "买入", "購入"]),
    ("chain", ["cadena", "chaîne", "Chain", "rede", "сеть", "链", "チェーン"]),
    ("receive to", ["recibir en", "recevoir sur", "empfangen an", "receber em", "получить на", "接收至", "受取先"]),
    ("provider", ["proveedor", "fournisseur", "Anbieter", "provedor", "провайдер", "提供商", "プロバイダー"]),
    ("you get", ["recibes", "vous recevez", "du erhältst", "você recebe", "вы получите", "你将获得", "受取額"]),
    ("kyc level", ["nivel kyc", "niveau kyc", "KYC-Stufe", "nível kyc", "уровень kyc", "kyc 等级", "kyc レベル"]),
    ("none", ["ninguno", "aucun", "keine", "nenhum", "нет", "无", "なし"]),
    ("rare", ["raro", "rare", "selten", "raro", "редко", "很少", "まれ"]),
    ("may ask", ["puede pedir", "peut demander", "kann fragen", "pode pedir", "может спросить", "可能要求", "場合あり"]),
    ("kyc level · 0 none  1 rare  2 may ask", ["nivel kyc · 0 ninguno  1 raro  2 puede pedir", "niveau kyc · 0 aucun  1 rare  2 peut demander", "KYC-Stufe · 0 keine  1 selten  2 kann fragen", "nível kyc · 0 nenhum  1 raro  2 pode pedir", "уровень kyc · 0 нет  1 редко  2 может спросить", "kyc 等级 · 0 无  1 很少  2 可能要求", "kyc レベル · 0 なし  1 まれ  2 場合あり"]),
    ("says it does not routinely ask for ID, though it may where its policy or the law requires", ["dice que no suele pedir identificación, aunque puede hacerlo si su política o la ley lo exige", "dit ne pas demander de pièce d'identité en général, mais peut le faire si sa politique ou la loi l'exige", "laut eigener Angabe wird normalerweise kein Ausweis verlangt, aber je nach Richtlinie oder Gesetz doch möglich", "diz que não costuma pedir identificação, mas pode pedir se a sua política ou a lei exigir", "сообщает, что обычно не просит удостоверение, но может запросить, если требует политика или закон", "称通常不要求身份证明，但按其政策或法律要求时可能要求", "通常は本人確認を求めないと回答。ただし方針や法律により求める場合あり"]),
    ("says it asks for ID infrequently", ["dice que pide identificación con poca frecuencia", "dit demander rarement une pièce d'identité", "laut eigener Angabe wird selten ein Ausweis verlangt", "diz que pede identificação com pouca frequência", "сообщает, что редко просит удостоверение", "称很少要求身份证明", "本人確認を求めることはまれと回答"]),
    ("may ask for ID", ["puede pedir identificación", "peut demander une pièce d'identité", "kann einen Ausweis verlangen", "pode pedir identificação", "может запросить удостоверение", "可能要求身份证明", "本人確認を求める場合あり"]),
    ("kyc {} {} — {}", ["kyc {} {} — {}", "kyc {} {} — {}", "KYC {} {} — {}", "kyc {} {} — {}", "kyc {} {} — {}", "kyc {} {} — {}", "kyc {} {} — {}"]),
    ("rates by CypherGoat — no fee of its own, no custody", ["tipos de CypherGoat — sin comisión propia, sin custodia", "taux par CypherGoat — pas de frais propres, pas de garde", "Kurse von CypherGoat — keine eigene Gebühr, keine Verwahrung", "taxas por CypherGoat — sem taxa própria, sem custódia", "курсы от CypherGoat — без своей комиссии, без хранения", "汇率由 CypherGoat 提供 — 自身不收费用，也不托管资金", "レート提供 CypherGoat — 独自の手数料なし、資産の保管なし"]),
    ("rates by GhostSwap — direct counterparty, holds the deposit during the swap", ["tipos de GhostSwap — contraparte directa, guarda el depósito durante el intercambio", "taux par GhostSwap — contrepartie directe, garde le dépôt pendant l'échange", "Kurse von GhostSwap — direkte Gegenpartei, verwahrt die Einzahlung während des Tauschs", "taxas por GhostSwap — contraparte direta, guarda o depósito durante a troca", "курсы от GhostSwap — прямая сторона сделки, хранит депозит во время обмена", "汇率由 GhostSwap 提供 — 直接对手方，兑换期间托管存款", "レート提供 GhostSwap — 直接の取引相手、スワップ中は入金を保管"]),
    ("best · you get {} {} via {}", ["mejor · recibes {} {} vía {}", "meilleur · vous recevez {} {} via {}", "best · du erhältst {} {} über {}", "melhor · você recebe {} {} via {}", "лучший · вы получите {} {} через {}", "最佳 · 可得 {} {}，经由 {}", "最良 · {} {} を {} 経由で受取"]),
    ("no quotes yet — [enter] to fetch", ["aún sin cotizaciones — [enter] para buscar", "aucun devis — [entrée] pour charger", "noch keine Angebote — [enter] zum Laden", "ainda sem cotações — [enter] para buscar", "котировок нет — [enter] запросить", "暂无报价 — [enter] 获取", "見積もりなし — [enter] で取得"]),
    ("trade", ["operación", "échange", "Trade", "operação", "сделка", "交易", "取引"]),
    ("quoting…", ["cotizando…", "devis en cours…", "Angebot wird geladen…", "cotando…", "запрос котировки…", "正在报价…", "見積もり中…"]),
    ("creating swap…", ["creando intercambio…", "création de l'échange…", "Tausch wird erstellt…", "criando troca…", "создание обмена…", "正在创建兑换…", "スワップを作成中…"]),
    ("enter an amount first", ["introduce un importe primero", "saisissez d'abord un montant", "zuerst einen Betrag eingeben", "digite um valor primeiro", "сначала введите сумму", "请先输入金额", "先に金額を入力"]),
    ("pick two different tickers", ["elige dos tickers distintos", "choisissez deux tickers différents", "zwei verschiedene Ticker wählen", "escolha dois tickers diferentes", "выберите два разных тикера", "请选择两个不同的币种", "異なる2つのティッカーを選択"]),
    ("quote first (enter)", ["cotiza primero (enter)", "devisez d'abord (entrée)", "zuerst Angebot holen (enter)", "cote primeiro (enter)", "сначала котировка (enter)", "请先报价（enter）", "先に見積もり（enter）"]),
    ("a {} payout address is needed", ["se necesita una dirección de pago {}", "une adresse de versement {} est requise", "eine {} Auszahlungsadresse wird benötigt", "é necessária uma morada de pagamento {}", "нужен адрес для выплаты {}", "需要 {} 收款地址", "{} の受取アドレスが必要"]),
    ("{} is below the {} {} minimum", ["{} está por debajo del mínimo de {} {}", "{} est en dessous du minimum de {} {}", "{} liegt unter dem Minimum von {} {}", "{} está abaixo do mínimo de {} {}", "{} меньше минимума {} {}", "{} 低于 {} {} 的最低额", "{} は {} {} の最小額を下回っています"]),
    ("send the deposit", ["envía el depósito", "envoyez le dépôt", "Einzahlung senden", "envie o depósito", "отправьте депозит", "请发送存款", "入金を送金"]),
    ("waiting for deposit", ["esperando el depósito", "en attente du dépôt", "warte auf Einzahlung", "aguardando o depósito", "ожидание депозита", "等待存款", "入金待ち"]),
    ("deposit confirming", ["confirmando el depósito", "dépôt en confirmation", "Einzahlung wird bestätigt", "confirmando o depósito", "подтверждение депозита", "存款确认中", "入金確認中"]),
    ("provider sending", ["el proveedor está enviando", "le fournisseur envoie", "Anbieter sendet", "o provedor está enviando", "провайдер отправляет", "服务商发送中", "プロバイダー送金中"]),
    ("finished", ["completado", "terminé", "abgeschlossen", "concluído", "завершено", "已完成", "完了"]),
    ("failed — contact support", ["falló — contacta con soporte", "échec — contactez le support", "fehlgeschlagen — Support kontaktieren", "falhou — contate o suporte", "ошибка — обратитесь в поддержку", "失败 — 联系客服", "失敗 — サポートに連絡"]),
    ("expired", ["caducado", "expiré", "abgelaufen", "expirado", "истёк", "已过期", "期限切れ"]),
    ("halted — contact support", ["detenido — contacta con soporte", "arrêté — contactez le support", "angehalten — Support kontaktieren", "parado — contate o suporte", "остановлено — обратитесь в поддержку", "已暂停 — 联系客服", "停止 — サポートに連絡"]),
    ("refunded", ["reembolsado", "remboursé", "erstattet", "reembolsado", "возвращено", "已退款", "返金済み"]),
    ("on hold — contact GhostSwap support", ["en espera — contacta con soporte de GhostSwap", "en attente — contactez le support GhostSwap", "angehalten — GhostSwap-Support kontaktieren", "em espera — contate o suporte GhostSwap", "на удержании — обратитесь в поддержку GhostSwap", "暂挂 — 联系 GhostSwap 客服", "保留中 — GhostSwap サポートに連絡"]),
    ("overdue — no deposit in time", ["vencido — sin depósito a tiempo", "en retard — pas de dépôt à temps", "überfällig — keine Einzahlung rechtzeitig", "vencido — sem depósito a tempo", "просрочено — депозит не поступил вовремя", "已逾期 — 未及时存款", "期限切れ — 入金が間に合わず"]),
    ("send exactly", ["enviar exactamente", "envoyer exactement", "genau senden", "enviar exatamente", "отправить ровно", "精确发送", "正確に送金"]),
    ("received", ["recibido", "reçu", "erhalten", "recebido", "получено", "已收到", "受取済み"]),
    ("memo", ["memo", "mémo", "Memo", "memo", "мемо", "备注", "メモ"]),
    // Outputs.
    ("no unspent outputs yet", ["aún no hay salidas sin gastar", "pas encore de sorties non dépensées", "noch keine unverbrauchten Outputs", "ainda sem saídas não gastas", "неизрасходованных выходов нет", "暂无未花费输出", "未使用出力なし"]),
    ("none — sends pick automatically", ["ninguno — los envíos eligen solos", "aucun — les envois choisissent seuls", "keine — Senden wählt automatisch", "nenhum — envios escolhem sozinhos", "нет — отправка выберет сама", "无 — 发送时自动选择", "なし — 送金時に自動選択"]),
    // Receive.
    ("request", ["solicitud", "demande", "Anfrage", "solicitação", "запрос", "请求", "リクエスト"]),
    ("holdings", ["saldos", "avoirs", "Bestände", "saldos", "балансы", "余额分布", "保有額"]),
    ("nothing on any address yet", ["nada en ninguna dirección aún", "rien sur aucune adresse", "noch nichts auf einer Adresse", "nada em nenhum endereço ainda", "на адресах пока пусто", "各地址暂无余额", "どのアドレスにも残高なし"]),
    ("scan", ["escanear", "scanner", "scannen", "escanear", "сканировать", "扫描", "スキャン"]),
    ("hidden", ["oculto", "masqué", "verborgen", "oculto", "скрыто", "已隐藏", "非表示"]),
    // Node.
    ("node", ["nodo", "nœud", "Knoten", "nó", "узел", "节点", "ノード"]),
    ("net · n", ["red · n", "réseau · n", "Netz · n", "rede · n", "сеть · n", "网络 · n", "ネット · n"]),
    ("host", ["host", "hôte", "Host", "host", "хост", "主机", "ホスト"]),
    ("add node", ["añadir nodo", "ajouter un nœud", "Knoten hinzufügen", "adicionar nó", "добавить узел", "添加节点", "ノードを追加"]),
    ("host / url", ["host / url", "hôte / url", "Host / URL", "host / url", "хост / url", "主机 / URL", "ホスト / URL"]),
    ("username", ["usuario", "utilisateur", "Benutzername", "usuário", "логин", "用户名", "ユーザー名"]),
    ("password", ["contraseña", "mot de passe", "Passwort", "senha", "пароль", "密码", "パスワード"]),
    ("login is optional — enter connects · esc cancels", ["el inicio de sesión es opcional — enter conecta · esc cancela", "identifiants facultatifs — entrée connecte · esc annule", "Anmeldung optional — enter verbindet · esc bricht ab", "login opcional — enter conecta · esc cancela", "вход необязателен — enter подключает · esc отмена", "登录可选 — enter 连接 · esc 取消", "ログインは任意 — enter 接続 · esc 取消"]),
    ("probe · r", ["sondeo · r", "sonde · r", "Probe · r", "sonda · r", "проверка · r", "探测 · r", "応答 · r"]),
    ("custom host", ["host personalizado", "hôte personnalisé", "eigener Host", "host personalizado", "свой хост", "自定义主机", "カスタムホスト"]),
    ("network", ["red", "réseau", "Netz", "rede", "сеть", "网络", "ネットワーク"]),
    ("service", ["servicio", "service", "Dienst", "serviço", "служба", "服务", "サービス"]),
    ("testing every listed node…", ["probando todos los nodos…", "test de tous les nœuds…", "teste alle Knoten…", "testando todos os nós…", "проверка всех узлов…", "正在测试所有节点…", "全ノードをテスト中…"]),
    ("n nets · r re-tests · enter connects · other nets switch when locked", ["n redes · r reintenta · enter conecta · otras redes al bloquear", "n réseaux · r reteste · entrée connecte · autres réseaux une fois verrouillé", "n Netze · r prüft erneut · enter verbindet · andere Netze im Sperrbildschirm", "n redes · r retesta · enter conecta · outras redes quando bloqueado", "n сетей · r повтор · enter подключить · другие сети при блокировке", "n 网络 · r 重测 · enter 连接 · 其他网络需锁定", "n ネット · r 再テスト · enter 接続 · 他はロック時"]),
    ("or pick local — run cuprate here (stagenet first, mainnet is ~200GB)", ["o elige local — ejecuta cuprate aquí (stagenet primero, mainnet ~200GB)", "ou local — lancez cuprate ici (stagenet d'abord, mainnet ~200GB)", "oder lokal — cuprate hier starten (erst Stagenet, Mainnet ~200GB)", "ou local — rode cuprate aqui (stagenet primeiro, mainnet ~200GB)", "или локальный — запустить cuprate здесь (сначала stagenet, mainnet ~200GB)", "或本地 — 在此运行 cuprate（先 stagenet，mainnet 约 200GB）", "または local — ここで cuprate を実行（stagenet 優先、mainnet は約200GB）"]),
    ("nodes · every network", ["nodos · todas las redes", "nœuds · tous les réseaux", "Knoten · alle Netze", "nós · todas as redes", "узлы · все сети", "节点 · 所有网络", "ノード · 全ネットワーク"]),
    ("nodes · {} only", ["nodos · solo {}", "nœuds · {} seulement", "Knoten · nur {}", "nós · só {}", "узлы · только {}", "节点 · 仅 {}", "ノード · {} のみ"]),
    // Local node.
    ("local node", ["nodo local", "nœud local", "lokaler Knoten", "nó local", "локальный узел", "本地节点", "ローカルノード"]),
    ("rpc", ["rpc", "rpc", "rpc", "rpc", "rpc", "rpc", "rpc"]),
    ("peers unknown", ["pares desconocidos", "pairs inconnus", "Peers unbekannt", "pares desconhecidos", "пиры неизвестны", "对等节点未知", "ピア不明"]),
    ("1 peer", ["1 par", "1 pair", "1 Peer", "1 par", "1 пир", "1 个对等节点", "1 ピア"]),
    ("{} peers", ["{} pares", "{} pairs", "{} Peers", "{} pares", "{} пиров", "{} 个对等节点", "{} ピア"]),
    ("{} of {}", ["{} de {}", "{} sur {}", "{} von {}", "{} de {}", "{} из {}", "{} / {}", "{} / {}"]),
    ("rate", ["velocidad", "vitesse", "Rate", "taxa", "скорость", "速率", "速度"]),
    ("disk", ["disco", "disque", "Disk", "disco", "диск", "磁盘", "ディスク"]),
    ("version", ["versión", "version", "Version", "versão", "версия", "版本", "バージョン"]),
    ("wallet", ["cartera", "portefeuille", "Wallet", "carteira", "кошелёк", "钱包", "ウォレット"]),
    ("steps", ["pasos", "étapes", "Schritte", "passos", "шаги", "步骤", "ステップ"]),
    ("data", ["datos", "données", "Daten", "dados", "данные", "数据", "データ"]),
    ("log", ["registro", "journal", "Log", "log", "журнал", "日志", "ログ"]),
    ("on this node", ["en este nodo", "sur ce nœud", "auf diesem Knoten", "neste nó", "на этом узле", "在此节点", "このノード上"]),
    ("elsewhere — this one syncs anyway", ["en otro lugar — este se sincroniza igual", "ailleurs — celui-ci se synchronise quand même", "anderswo — dieser synchronisiert trotzdem", "em outro lugar — este sincroniza mesmo assim", "в другом месте — этот всё равно синхронизируется", "在别处 — 此节点仍会同步", "別の場所 — このノードは同期します"]),
    ("nothing logged yet", ["aún no hay registros", "rien dans le journal", "noch nichts protokolliert", "ainda sem registros", "в журнале пусто", "暂无日志", "ログなし"]),
    ("enter starts cuprate here, as a child of this process", ["enter inicia cuprate aquí, como hijo de este proceso", "entrée lance cuprate ici, comme enfant de ce processus", "enter startet cuprate hier als Kindprozess", "enter inicia o cuprate aqui, como filho deste processo", "enter запускает cuprate здесь, дочерним процессом", "enter 在此启动 cuprate（子进程）", "enter でここで cuprate を子プロセス起動"]),
    // Miner.
    ("mining", ["minando", "minage", "mining", "minerando", "майнинг", "挖矿中", "マイニング中"]),
    ("phase", ["fase", "phase", "Phase", "fase", "фаза", "阶段", "フェーズ"]),
    ("payout", ["pago", "paiement", "Auszahlung", "pagamento", "выплата", "付款", "支払先"]),
    ("seed", ["semilla", "graine", "Seed", "semente", "сид", "种子", "シード"]),
    ("prev", ["previo", "précédent", "Vorher", "anterior", "пред.", "前块", "前ブロック"]),
    ("reserved", ["reservado", "réservé", "reserviert", "reservado", "зарезервировано", "保留", "予約"]),
    ("hashrate", ["tasa de hash", "taux de hachage", "Hashrate", "taxa de hash", "хэшрейт", "算力", "ハッシュレート"]),
    ("per thread", ["por hilo", "par thread", "pro Thread", "por thread", "на поток", "每线程", "スレッド毎"]),
    ("expected", ["esperado", "estimé", "erwartet", "esperado", "ожидается", "预计", "予想"]),
    ("hashes", ["hashes", "hashes", "Hashes", "hashes", "хэши", "哈希", "ハッシュ"]),
    ("total hashes", ["hashes totales", "hashes totaux", "Hashes gesamt", "hashes totais", "всего хэшей", "总哈希", "総ハッシュ"]),
    ("elapsed", ["transcurrido", "écoulé", "verstrichen", "decorrido", "прошло", "已用", "経過"]),
    ("template", ["plantilla", "modèle", "Template", "modelo", "шаблон", "模板", "テンプレート"]),
    ("templates", ["plantillas", "modèles", "Templates", "modelos", "шаблоны", "模板数", "テンプレート数"]),
    ("found", ["encontrados", "trouvés", "gefunden", "encontrados", "найдено", "已找到", "発見"]),
    ("rejected", ["rechazados", "rejetés", "abgelehnt", "rejeitados", "отклонено", "被拒", "拒否"]),
    ("last block", ["último bloque", "dernier bloc", "letzter Block", "último bloco", "последний блок", "最新区块", "最新ブロック"]),
    ("enter starts the search against the connected daemon", ["enter inicia la búsqueda contra el nodo conectado", "entrée lance la recherche sur le nœud connecté", "enter startet die Suche gegen den verbundenen Daemon", "enter inicia a busca contra o nó conectado", "enter запускает поиск на подключённом узле", "enter 开始对已连接节点挖矿", "enter で接続中のノードで探索開始"]),
    // Node settings card.
    ("node settings", ["ajustes del nodo", "réglages du nœud", "Knoten-Einstellungen", "ajustes do nó", "настройки узла", "节点设置", "ノード設定"]),
    ("edit", ["editar", "modifier", "ändern", "editar", "изменить", "编辑", "編集"]),
    ("close", ["cerrar", "fermer", "schließen", "fechar", "закрыть", "关闭", "閉じる"]),
    ("file", ["archivo", "fichier", "Datei", "arquivo", "файл", "文件", "ファイル"]),
    ("enter saves the value · esc cancels", ["enter guarda el valor · esc cancela", "entrée enregistre · esc annule", "enter speichert · esc bricht ab", "enter salva o valor · esc cancela", "enter сохраняет · esc отменяет", "enter 保存 · esc 取消", "enter 保存 · esc 取消"]),
    // Cards and overlays.
    ("commands", ["comandos", "commandes", "Befehle", "comandos", "команды", "命令", "コマンド"]),
    ("keys", ["teclas", "touches", "Tasten", "teclas", "клавиши", "按键", "キー"]),
    ("debug", ["depuración", "débogage", "Debug", "depuração", "отладка", "调试", "デバッグ"]),
    ("change password", ["cambiar contraseña", "changer le mot de passe", "Passwort ändern", "mudar senha", "сменить пароль", "更改密码", "パスワード変更"]),
    ("seed backup", ["copia de la semilla", "sauvegarde de la graine", "Seed-Sicherung", "backup da semente", "резервная копия сида", "种子备份", "シードのバックアップ"]),
    ("contacts", ["contactos", "contacts", "Kontakte", "contatos", "контакты", "联系人", "連絡先"]),
    ("receive", ["recibir", "recevoir", "empfangen", "receber", "получить", "接收", "受取"]),
    ("donate", ["donar", "faire un don", "spenden", "doar", "донат", "捐赠", "寄付"]),
    ("create wallet", ["crear cartera", "créer un portefeuille", "Wallet erstellen", "criar carteira", "создать кошелёк", "创建钱包", "ウォレット作成"]),
    ("restore wallet", ["restaurar cartera", "restaurer un portefeuille", "Wallet wiederherstellen", "restaurar carteira", "восстановить кошелёк", "恢复钱包", "ウォレット復元"]),
    ("open wallet", ["abrir cartera", "ouvrir un portefeuille", "Wallet öffnen", "abrir carteira", "открыть кошелёк", "打开钱包", "ウォレットを開く"]),
    ("Before a wallet is open", ["Antes de abrir una cartera", "Avant d'ouvrir un portefeuille", "Bevor eine Wallet offen ist", "Antes de abrir uma carteira", "Пока кошелёк не открыт", "钱包未打开时", "ウォレット未起動時"]),
    ("? or esc closes this", ["? o esc cierra esto", "? ou esc ferme ceci", "? oder esc schließt", "? ou esc fecha isto", "? или esc закрывает", "? 或 esc 关闭", "? または esc で閉じる"]),
    // Pickers.
    ("filter", ["filtro", "filtre", "Filter", "filtro", "фильтр", "筛选", "絞り込み"]),
    ("type a code or name", ["escribe un código o nombre", "tapez un code ou nom", "Code oder Namen tippen", "digite um código ou nome", "введите код или имя", "输入代码或名称", "コードか名前を入力"]),
    ("ticker, name or chain", ["ticker, nombre o cadena", "ticker, nom ou chaîne", "Ticker, Name oder Chain", "ticker, nome ou rede", "тикер, имя или сеть", "代码、名称或链", "ティッカー・名前・チェーン"]),
    ("esc close", ["esc cerrar", "esc fermer", "esc schließen", "esc fechar", "esc закрыть", "esc 关闭", "esc 閉じる"]),
    ("esc clear", ["esc limpiar", "esc effacer", "esc leeren", "esc limpar", "esc очистить", "esc 清除", "esc クリア"]),
    ("nothing matches — cyphergoat does not trade it", ["nada coincide — cyphergoat no lo opera", "aucun résultat — cyphergoat ne l'échange pas", "nichts passt — cyphergoat handelt es nicht", "nada corresponde — a cyphergoat não negocia", "нет совпадений — cyphergoat не торгует этим", "无匹配 — cyphergoat 不支持", "一致なし — cyphergoat 非対応"]),
    ("no currency matches", ["ninguna moneda coincide", "aucune devise", "keine Währung passt", "nenhuma moeda corresponde", "валют нет", "无匹配货币", "通貨なし"]),
    ("↑↓ preview · enter apply · esc cancel", ["↑↓ previsualizar · enter aplicar · esc cancelar", "↑↓ aperçu · entrée appliquer · esc annuler", "↑↓ Vorschau · enter anwenden · esc abbrechen", "↑↓ prévia · enter aplicar · esc cancelar", "↑↓ предпросмотр · enter применить · esc отмена", "↑↓ 预览 · enter 应用 · esc 取消", "↑↓ プレビュー · enter 適用 · esc 取消"]),
    ("sell · asset and chain", ["vender · activo y cadena", "vendre · actif et chaîne", "verkaufen · Asset und Chain", "vender · ativo e rede", "продать · актив и сеть", "卖出 · 资产与链", "売却 · 資産とチェーン"]),
    ("buy · asset and chain", ["comprar · activo y cadena", "acheter · actif et chaîne", "kaufen · Asset und Chain", "comprar · ativo e rede", "купить · актив и сеть", "买入 · 资产与链", "購入 · 資産とチェーン"]),
    ("receive to · own address", ["recibir en · dirección propia", "recevoir sur · adresse perso", "empfangen an · eigene Adresse", "receber em · endereço próprio", "получить на · свой адрес", "接收至 · 自有地址", "受取先 · 自分のアドレス"]),
    ("no contacts on this network yet", ["aún no hay contactos en esta red", "aucun contact sur ce réseau", "noch keine Kontakte in diesem Netz", "ainda sem contatos nesta rede", "контактов в этой сети нет", "此网络暂无联系人", "このネットワークに連絡先なし"]),
    ("add one with /contact add <name> <address>", ["añade uno con /contact add <nombre> <dirección>", "ajoutez-en avec /contact add <nom> <adresse>", "hinzufügen mit /contact add <Name> <Adresse>", "adicione com /contact add <nome> <endereço>", "добавьте: /contact add <имя> <адрес>", "用 /contact add <名称> <地址> 添加", "/contact add <名前> <アドレス> で追加"]),
    ("↑↓ pick · a add · enter fills the destination · esc close", ["↑↓ elegir · a añadir · enter rellena el destino · esc cerrar", "↑↓ choisir · a ajouter · entrée remplit la destination · esc fermer", "↑↓ wählen · a hinzufügen · enter füllt das Ziel · esc schließen", "↑↓ escolher · a adicionar · enter preenche o destino · esc fechar", "↑↓ выбрать · a добавить · enter заполнит получателя · esc закрыть", "↑↓ 选择 · a 添加 · enter 填入收款地址 · esc 关闭", "↑↓ 選択 · a 追加 · enter で宛先入力 · esc 閉じる"]),
    ("↑↓ pick · a add · enter copies the address · esc close", ["↑↓ elegir · a añadir · enter copia la dirección · esc cerrar", "↑↓ choisir · a ajouter · entrée copie l'adresse · esc fermer", "↑↓ wählen · a hinzufügen · enter kopiert die Adresse · esc schließen", "↑↓ escolher · a adicionar · enter copia o endereço · esc fechar", "↑↓ выбрать · a добавить · enter копирует адрес · esc закрыть", "↑↓ 选择 · a 添加 · enter 复制地址 · esc 关闭", "↑↓ 選択 · a 追加 · enter でアドレスコピー · esc 閉じる"]),
    ("press a to add a contact · esc close", ["pulsa a para añadir un contacto · esc cerrar", "tapez a pour ajouter un contact · esc fermer", "a drücken, um einen Kontakt hinzuzufügen · esc schließen", "pressione a para adicionar um contato · esc fechar", "нажмите a, чтобы добавить контакт · esc закрыть", "按 a 添加联系人 · esc 关闭", "a で連絡先を追加 · esc 閉じる"]),
    // Footer hints.
    ("esc back", ["esc volver", "esc retour", "esc zurück", "esc voltar", "esc назад", "esc 返回", "esc 戻る"]),
    ("c create  ·  / commands  ·  q quit", ["c crear  ·  / comandos  ·  q salir", "c créer  ·  / commandes  ·  q quitter", "c erstellen  ·  / Befehle  ·  q beenden", "c criar  ·  / comandos  ·  q sair", "c создать  ·  / команды  ·  q выход", "c 创建  ·  / 命令  ·  q 退出", "c 作成  ·  / コマンド  ·  q 終了"]),
    ("tab field  enter  esc back", ["tab campo  enter  esc volver", "tab champ  entrée  esc retour", "tab Feld  enter  esc zurück", "tab campo  enter  esc voltar", "tab поле  enter  esc назад", "tab 字段  enter  esc 返回", "tab 項目  enter  esc 戻る"]),
    ("tab next field  enter  esc back", ["tab siguiente campo  enter  esc volver", "tab champ suivant  entrée  esc retour", "tab nächstes Feld  enter  esc zurück", "tab próximo campo  enter  esc voltar", "tab следующее поле  enter  esc назад", "tab 下一字段  enter  esc 返回", "tab 次の項目  enter  esc 戻る"]),
    ("↑↓ preview  enter apply  esc cancel", ["↑↓ previsualizar  enter aplicar  esc cancelar", "↑↓ aperçu  entrée appliquer  esc annuler", "↑↓ Vorschau  enter anwenden  esc abbrechen", "↑↓ prévia  enter aplicar  esc cancelar", "↑↓ предпросмотр  enter применить  esc отмена", "↑↓ 预览  enter 应用  esc 取消", "↑↓ プレビュー  enter 適用  esc 取消"]),
    ("type filter  ↑↓ pick  enter quote  ·  esc", ["escribe filtro  ↑↓ elegir  enter cotizar  ·  esc", "tapez filtre  ↑↓ choisir  entrée devis  ·  esc", "Filter tippen  ↑↓ wählen  enter Angebot  ·  esc", "digite filtro  ↑↓ escolher  enter cotação  ·  esc", "фильтр  ↑↓ выбрать  enter котировка  ·  esc", "输入筛选  ↑↓ 选择  enter 报价  ·  esc", "絞り込み  ↑↓ 選択  enter 見積  ·  esc"]),
    ("↑↓ pick  enter quote  ·  p pin  s sort  ·  esc", ["↑↓ elegir  enter cotizar  ·  p fijar  s ordenar  ·  esc", "↑↓ choisir  entrée devis  ·  p épingler  s trier  ·  esc", "↑↓ wählen  enter Angebot  ·  p pinnen  s sortieren  ·  esc", "↑↓ escolher  enter cotação  ·  p fixar  s ordenar  ·  esc", "↑↓ выбрать  enter котировка  ·  p закрепить  s сортировка  ·  esc", "↑↓ 选择  enter 报价  ·  p 固定  s 排序  ·  esc", "↑↓ 選択  enter 見積  ·  p 固定  s 並替  ·  esc"]),
    ("↑↓ pick  enter take  ·  esc", ["↑↓ elegir  enter tomar  ·  esc", "↑↓ choisir  entrée prendre  ·  esc", "↑↓ wählen  enter übernehmen  ·  esc", "↑↓ escolher  enter pegar  ·  esc", "↑↓ выбрать  enter взять  ·  esc", "↑↓ 选择  enter 采用  ·  esc", "↑↓ 選択  enter 決定  ·  esc"]),
    ("↑↓ pick  enter  a add  n net  r re-test  tab custom  esc back", ["↑↓ elegir  enter  a añadir  n red  r reintentar  tab propio  esc volver", "↑↓ choisir  entrée  a ajouter  n réseau  r retester  tab perso  esc retour", "↑↓ wählen  enter  a hinzufügen  n Netz  r erneut  tab eigener  esc zurück", "↑↓ escolher  enter  a adicionar  n rede  r retestar  tab próprio  esc voltar", "↑↓ выбрать  enter  a добавить  n сеть  r повтор  tab свой  esc назад", "↑↓ 选择  enter  a 添加  n 网络  r 重测  tab 自定义  esc 返回", "↑↓ 選択  enter  a 追加  n ネット  r 再テスト  tab カスタム  esc 戻る"]),
    ("tab field  ^A batch  ^O contacts  enter review  esc back", ["tab campo  ^A lote  ^O contactos  enter revisar  esc volver", "tab champ  ^A lot  ^O contacts  entrée vérifier  esc retour", "tab Feld  ^A Stapel  ^O Kontakte  enter prüfen  esc zurück", "tab campo  ^A lote  ^O contatos  enter revisar  esc voltar", "tab поле  ^A пакет  ^O контакты  enter проверка  esc назад", "tab 字段  ^A 批量  ^O 联系人  enter 复核  esc 返回", "tab 項目  ^A 一括  ^O 連絡先  enter 確認  esc 戻る"]),
    ("n new  r name  ^O contacts  ↑↓ switch  ·  c copy  ·  esc back", ["n nueva  r nombrar  ^O contactos  ↑↓ cambiar  ·  c copiar  ·  esc volver", "n nouvelle  r nommer  ^O contacts  ↑↓ changer  ·  c copier  ·  esc retour", "n neu  r benennen  ^O Kontakte  ↑↓ wechseln  ·  c kopieren  ·  esc zurück", "n novo  r nomear  ^O contatos  ↑↓ trocar  ·  c copiar  ·  esc voltar", "n новый  r имя  ^O контакты  ↑↓ смена  ·  c копировать  ·  esc назад", "n 新建  r 命名  ^O 联系人  ↑↓ 切换  ·  c 复制  ·  esc 返回", "n 新規  r 命名  ^O 連絡先  ↑↓ 切替  ·  c コピー  ·  esc 戻る"]),
    ("n new  ·  a amount  ·  c copy address  ·  esc back", ["n nueva  ·  a importe  ·  c copiar dirección  ·  esc volver", "n nouvelle  ·  a montant  ·  c copier l'adresse  ·  esc retour", "n neu  ·  a Betrag  ·  c Adresse kopieren  ·  esc zurück", "n novo  ·  a valor  ·  c copiar endereço  ·  esc voltar", "n новый  ·  a сумма  ·  c копировать адрес  ·  esc назад", "n 新建  ·  a 金额  ·  c 复制地址  ·  esc 返回", "n 新規  ·  a 金額  ·  c アドレスコピー  ·  esc 戻る"]),
    ("n new  ·  a amount  ·  c copy link  ·  esc back", ["n nueva  ·  a importe  ·  c copiar enlace  ·  esc volver", "n nouvelle  ·  a montant  ·  c copier le lien  ·  esc retour", "n neu  ·  a Betrag  ·  c Link kopieren  ·  esc zurück", "n novo  ·  a valor  ·  c copiar link  ·  esc voltar", "n новый  ·  a сумма  ·  c копировать ссылку  ·  esc назад", "n 新建  ·  a 金额  ·  c 复制链接  ·  esc 返回", "n 新規  ·  a 金額  ·  c リンクコピー  ·  esc 戻る"]),
    ("↑↓ row  ·  r name  ·  f freeze/thaw  ·  s pick for send  ·  esc back", ["↑↓ fila  ·  r nombrar  ·  f congelar/descongelar  ·  s elegir para enviar  ·  esc volver", "↑↓ ligne  ·  r nommer  ·  f geler/dégeler  ·  s choisir pour l'envoi  ·  esc retour", "↑↓ Zeile  ·  r benennen  ·  f einfrieren/auftauen  ·  s zum Senden wählen  ·  esc zurück", "↑↓ linha  ·  r nomear  ·  f congelar/descongelar  ·  s escolher para enviar  ·  esc voltar", "↑↓ строка  ·  r имя  ·  f заморозить/разморозить  ·  s выбрать для отправки  ·  esc назад", "↑↓ 行  ·  r 命名  ·  f 冻结/解冻  ·  s 选为发送  ·  esc 返回", "↑↓ 行  ·  r 命名  ·  f 凍結/解除  ·  s 送金用に選択  ·  esc 戻る"]),
    ("enter start  p pool  ·  esc back", ["enter iniciar  p pool  ·  esc volver", "entrée démarrer  p pool  ·  esc retour", "enter starten  p Pool  ·  esc zurück", "enter iniciar  p pool  ·  esc voltar", "enter старт  p пул  ·  esc назад", "enter 开始  p 矿池  ·  esc 返回", "enter 開始  p プール  ·  esc 戻る"]),
    ("enter stop  p pool  ·  esc back (keeps mining)", ["enter detener  p pool  ·  esc volver (sigue minando)", "entrée arrêter  p pool  ·  esc retour (minage continue)", "enter stoppen  p Pool  ·  esc zurück (mining läuft weiter)", "enter parar  p pool  ·  esc voltar (continua minerando)", "enter стоп  p пул  ·  esc назад (майнинг идёт)", "enter 停止  p 矿池  ·  esc 返回（继续挖矿）", "enter 停止  p プール  ·  esc 戻る（採掘継続）"]),
    ("clear  ·  status  ·  esc back", ["limpiar  ·  estado  ·  esc volver", "effacer  ·  statut  ·  esc retour", "leeren  ·  Status  ·  esc zurück", "limpar  ·  status  ·  esc voltar", "очистить  ·  статус  ·  esc назад", "清除  ·  状态  ·  esc 返回", "クリア  ·  状態  ·  esc 戻る"]),
    ("enter connect  ·  s service  ·  o settings  ·  esc back", ["enter conectar  ·  s servicio  ·  o ajustes  ·  esc volver", "entrée connecter  ·  s service  ·  o réglages  ·  esc retour", "enter verbinden  ·  s Dienst  ·  o Einstellungen  ·  esc zurück", "enter conectar  ·  s serviço  ·  o ajustes  ·  esc voltar", "enter подключить  ·  s служба  ·  o настройки  ·  esc назад", "enter 连接  ·  s 服务  ·  o 设置  ·  esc 返回", "enter 接続  ·  s サービス  ·  o 設定  ·  esc 戻る"]),
    ("enter start/connect  ·  x stop  ·  s service  ·  o settings  ·  esc back", ["enter iniciar/conectar  ·  x detener  ·  s servicio  ·  o ajustes  ·  esc volver", "entrée démarrer/connecter  ·  x arrêter  ·  s service  ·  o réglages  ·  esc retour", "enter starten/verbinden  ·  x stoppen  ·  s Dienst  ·  o Einstellungen  ·  esc zurück", "enter iniciar/conectar  ·  x parar  ·  s serviço  ·  o ajustes  ·  esc voltar", "enter старт/подключить  ·  x стоп  ·  s служба  ·  o настройки  ·  esc назад", "enter 启动/连接  ·  x 停止  ·  s 服务  ·  o 设置  ·  esc 返回", "enter 起動/接続  ·  x 停止  ·  s サービス  ·  o 設定  ·  esc 戻る"]),
    ("c copy address  ·  enter re-quote  ·  tab edit  ·  esc back", ["c copiar dirección  ·  enter recotizar  ·  tab editar  ·  esc volver", "c copier l'adresse  ·  entrée re-devis  ·  tab modifier  ·  esc retour", "c Adresse kopieren  ·  enter neu quoten  ·  tab bearbeiten  ·  esc zurück", "c copiar endereço  ·  enter recotar  ·  tab editar  ·  esc voltar", "c копировать адрес  ·  enter новая котировка  ·  tab правка  ·  esc назад", "c 复制地址  ·  enter 重新报价  ·  tab 编辑  ·  esc 返回", "c アドレスコピー  ·  enter 再見積  ·  tab 編集  ·  esc 戻る"]),
    ("c copy address  ·  enter refresh status  ·  tab edit  ·  esc back", ["c copiar dirección  ·  enter actualizar estado  ·  tab editar  ·  esc volver", "c copier l'adresse  ·  entrée rafraîchir  ·  tab modifier  ·  esc retour", "c Adresse kopieren  ·  enter Status neu  ·  tab bearbeiten  ·  esc zurück", "c copiar endereço  ·  enter atualizar status  ·  tab editar  ·  esc voltar", "c копировать адрес  ·  enter обновить статус  ·  tab правка  ·  esc назад", "c 复制地址  ·  enter 刷新状态  ·  tab 编辑  ·  esc 返回", "c アドレスコピー  ·  enter 状態更新  ·  tab 編集  ·  esc 戻る"]),
    ("enter  acknowledge — these words are not saved anywhere else", ["enter  confirmar — estas palabras no se guardan en otro lugar", "entrée  confirmer — ces mots n'existent nulle part ailleurs", "enter  bestätigen — diese Wörter werden nirgends sonst gespeichert", "enter  confirmar — estas palavras não são salvas em outro lugar", "enter  подтвердить — эти слова больше нигде не хранятся", "enter  确认 — 这些词不会保存在别处", "enter  確認 — この単語は他に保存されません"]),
    ("c copies the words  ·  enter or esc puts them away", ["c copia las palabras  ·  enter o esc las oculta", "c copie les mots  ·  entrée ou esc les cache", "c kopiert die Wörter  ·  enter oder esc blendet aus", "c copia as palavras  ·  enter ou esc esconde", "c копирует слова  ·  enter или esc скрывает", "c 复制这些词  ·  enter 或 esc 收起", "c で単語をコピー  ·  enter か esc で閉じる"]),
    ("type the file password  enter reveals  esc cancels", ["escribe la contraseña del archivo  enter revela  esc cancela", "tapez le mot de passe  entrée révèle  esc annule", "Dateipasswort tippen  enter zeigt  esc bricht ab", "digite a senha do arquivo  enter revela  esc cancela", "пароль файла  enter покажет  esc отмена", "输入文件密码  enter 显示  esc 取消", "ファイルのパスワード  enter 表示  esc 取消"]),
    ("tab field  enter change  esc cancel", ["tab campo  enter cambiar  esc cancelar", "tab champ  entrée changer  esc annuler", "tab Feld  enter ändern  esc abbrechen", "tab campo  enter mudar  esc cancelar", "tab поле  enter сменить  esc отмена", "tab 字段  enter 更改  esc 取消", "tab 項目  enter 変更  esc 取消"]),
    ("tab field  enter connect  esc cancel", ["tab campo  enter conectar  esc cancelar", "tab champ  entrée connecter  esc annuler", "tab Feld  enter verbinden  esc abbrechen", "tab campo  enter conectar  esc cancelar", "tab поле  enter подключить  esc отмена", "tab 字段  enter 连接  esc 取消", "tab 項目  enter 接続  esc 取消"]),
    ("tab/←→ tabs  ·  type /  ·  s stealth off  ·  w/esc close  ·  q quit", ["tab/←→ pestañas  ·  escribe /  ·  s privacidad off  ·  w/esc cerrar  ·  q salir", "tab/←→ onglets  ·  tapez /  ·  s discret off  ·  w/esc fermer  ·  q quitter", "tab/←→ Tabs  ·  tippe /  ·  s Stealth aus  ·  w/esc schließen  ·  q beenden", "tab/←→ abas  ·  digite /  ·  s sigilo off  ·  w/esc fechar  ·  q sai", "tab/←→ вкладки  ·  введите /  ·  s скрытность выкл  ·  w/esc закрыть  ·  q выход", "tab/←→ 标签  ·  输入 /  ·  s 隐身 关闭  ·  w/esc 关闭钱包  ·  q 退出", "tab/←→ タブ  ·  /  ·  s ステルス オフ  ·  w/esc 閉じる  ·  q 終了"]),
    ("tab/←→ tabs  ·  type /  ·  f fiat on  ·  s stealth  ·  w/esc close  ·  q quit", ["tab/←→ pestañas  ·  escribe /  ·  f fiat on  ·  s privacidad  ·  w/esc cerrar  ·  q salir", "tab/←→ onglets  ·  tapez /  ·  f fiat on  ·  s discret  ·  w/esc fermer  ·  q quitter", "tab/←→ Tabs  ·  tippe /  ·  f Fiat an  ·  s Stealth  ·  w/esc schließen  ·  q beenden", "tab/←→ abas  ·  digite /  ·  f fiat on  ·  s sigilo  ·  w/esc fechar  ·  q sair", "tab/←→ вкладки  ·  введите /  ·  f фиат вкл  ·  s скрытность  ·  w/esc закрыть  ·  q выход", "tab/←→ 标签  ·  输入 /  ·  f 法币 开  ·  s 隐身  ·  w/esc 关闭钱包  ·  q 退出", "tab/←→ タブ  ·  /  ·  f 法定通貨 オン  ·  s ステルス  ·  w/esc 閉じる  ·  q 終了"]),
    ("tab/←→ tabs  ·  type /  ·  f fiat off  ·  s stealth  ·  w/esc close  ·  q quit", ["tab/←→ pestañas  ·  escribe /  ·  f fiat off  ·  s privacidad  ·  w/esc cerrar  ·  q salir", "tab/←→ onglets  ·  tapez /  ·  f fiat off  ·  s discret  ·  w/esc fermer  ·  q quitter", "tab/←→ Tabs  ·  tippe /  ·  f Fiat aus  ·  s Stealth  ·  w/esc schließen  ·  q beenden", "tab/←→ abas  ·  digite /  ·  f fiat off  ·  s sigilo  ·  w/esc fechar  ·  q sair", "tab/←→ вкладки  ·  введите /  ·  f фиат выкл  ·  s скрытность  ·  w/esc закрыть  ·  q выход", "tab/←→ 标签  ·  输入 /  ·  f 法币 关  ·  s 隐身  ·  w/esc 关闭钱包  ·  q 退出", "tab/←→ タブ  ·  /  ·  f 法定通貨 オフ  ·  s ステルス  ·  w/esc 閉じる  ·  q 終了"]),
    ("c copy  ·  o explorer  ·  w close  ·  enter / esc back", ["c copiar  ·  o explorador  ·  w cerrar  ·  enter / esc volver", "c copier  ·  o explorateur  ·  w fermer  ·  entrée / esc retour", "c kopieren  ·  o Explorer  ·  w schließen  ·  enter / esc zurück", "c copiar  ·  o explorador  ·  w fechar  ·  enter / esc voltar", "c копировать  ·  o обозреватель  ·  w закрыть  ·  enter / esc назад", "c 复制  ·  o 浏览器  ·  w 关闭钱包  ·  enter / esc 返回", "c コピー  ·  o エクスプローラー  ·  w 閉じる  ·  enter / esc 戻る"]),
    ("↑↓ pick  enter unlock  ·  c create  r rename  d delete  ·  q quit", ["↑↓ elegir  enter abrir  ·  c crear  r renombrar  d borrar  ·  q salir", "↑↓ choisir  entrée ouvrir  ·  c créer  r renommer  d supprimer  ·  q quitter", "↑↓ wählen  enter öffnen  ·  c erstellen  r umbenennen  d löschen  ·  q beenden", "↑↓ escolher  enter abrir  ·  c criar  r renomear  d excluir  ·  q sair", "↑↓ выбрать  enter открыть  ·  c создать  r переименовать  d удалить  ·  q выход", "↑↓ 选择  enter 打开  ·  c 创建  r 重命名  d 删除  ·  q 退出", "↑↓ 選択  enter 開く  ·  c 作成  r 名前変更  d 削除  ·  q 終了"]),
    ("Clear", ["Limpiar", "Effacer", "Leeren", "Limpar", "Очистить", "清除", "クリア"]),
    ("QR", ["QR", "QR", "QR", "QR", "QR", "QR", "QR"]),
    ("tip", ["cabeza", "tête", "Spitze", "topo", "верхушка", "顶端", "先端"]),
    ("scanned", ["escaneado", "analysé", "gescannt", "varrido", "просканировано", "已扫描", "スキャン済み"]),
    ("old", ["antiguo", "ancien", "alt", "antigo", "старый", "之前", "前"]),
    ("scanning recent", ["escaneando reciente", "analyse récente", "scannt aktuelle", "varrendo recente", "сканирование свежего", "扫描近期", "最新をスキャン中"]),
    ("backfilling", ["rellenando", "remplissage", "lädt nach", "preenchendo", "догрузка", "补齐中", "補完中"]),
    ("daemon", ["nodo", "nœud", "Daemon", "nó", "узел", "节点", "デーモン"]),
    ("batch", ["lote", "lot", "Stapel", "lote", "пакет", "批量", "バッチ"]),
    ("open", ["abierta", "ouvert", "offen", "aberta", "открыт", "已打开", "オープン"]),
    ("locked", ["bloqueada", "verrouillé", "gesperrt", "trancada", "заблокирован", "已锁定", "ロック中"]),
    ("pending — broadcast, waiting for a block", ["pendiente — difundida, esperando un bloque", "en attente — diffusée, bloc attendu", "ausstehend — gesendet, wartet auf Block", "pendente — transmitida, aguardando bloco", "ожидание — отправлена, ждёт блок", "待处理 — 已广播，等待区块", "保留中 — 送信済み、ブロック待ち"]),
    ("tip stale — head not confirmed", ["cabeza desfasada — punta sin confirmar", "tête obsolète — sommet non confirmé", "Spitze veraltet — Kopf unbestätigt", "topo desatualizado — ponta não confirmada", "верхушка устарела — глава не подтверждена", "顶端过期 — 链头未确认", "先端が古い — 先頭未確認"]),
    ("backfilling (balance provisional)", ["rellenando (saldo provisional)", "remplissage (solde provisoire)", "Nachladen (Guthaben vorläufig)", "preenchendo (saldo provisório)", "догрузка (баланс предварительный)", "补齐中（余额暂定）", "補完中（残高暫定）"]),
    ("not a {} address", ["no es una dirección {}", "n'est pas une adresse {}", "keine {} Adresse", "não é um endereço {}", "не адрес {}", "不是 {} 地址", "{} のアドレスではありません"]),
    ("exceeds unlocked {}", ["supera el disponible {}", "dépasse le disponible {}", "übersteigt verfügbar {}", "excede o disponível {}", "превышает доступное {}", "超过可用 {}", "利用可能 {} を超過"]),
    ("exceeds unlocked", ["supera el disponible", "dépasse le disponible", "übersteigt verfügbar", "excede o disponível", "превышает доступное", "超过可用", "利用可能を超過"]),
    (" — exceeds unlocked", [" — supera el disponible", " — dépasse le disponible", " — übersteigt verfügbar", " — excede o disponível", " — превышает доступное", " — 超过可用", " — 利用可能超過"]),
    ("Review — [enter] broadcasts", ["Revisar — [enter] difunde", "Vérifier — [entrée] diffuse", "Prüfen — [enter] sendet", "Revisar — [enter] transmite", "Проверка — [enter] отправляет", "复核 — [enter] 广播", "確認 — [enter] で送信"]),
    ("Review — {} recipients · [enter] broadcasts", ["Revisar — {} destinatarios · [enter] difunde", "Vérifier — {} destinataires · [entrée] diffuse", "Prüfen — {} Empfänger · [enter] sendet", "Revisar — {} destinatários · [enter] transmite", "Проверка — {} получателей · [enter] отправляет", "复核 — {} 收款人 · [enter] 广播", "確認 — {} 受取人 · [enter] で送信"]),
    ("Sweep — this empties the wallet · [enter] broadcasts", ["Vaciar — esto deja la cartera vacía · [enter] difunde", "Vider — ceci vide le portefeuille · [entrée] diffuse", "Leeren — dies leert die Wallet · [enter] sendet", "Esvaziar — isto esvazia a carteira · [enter] transmite", "Вывести — кошелёк опустеет · [enter] отправляет", "清空 — 钱包将被清空 · [enter] 广播", "全額送金 — ウォレットが空になります · [enter] で送信"]),
    ("nothing left — the wallet is emptied", ["no queda nada — la cartera queda vacía", "rien ne reste — le portefeuille est vidé", "nichts bleibt — die Wallet wird geleert", "nada resta — a carteira fica vazia", "ничего не остаётся — кошелёк пуст", "无剩余 — 钱包已清空", "残りなし — ウォレットは空になります"]),
    ("{} XMR back to main", ["{} XMR de vuelta a principal", "{} XMR de retour au principal", "{} XMR zurück zur Hauptadresse", "{} XMR de volta ao principal", "{} XMR обратно на основной", "{} XMR 返回主地址", "{} XMR をメインに戻す"]),
    ("outputs up to {} XMR — this empties the wallet", ["salidas hasta {} XMR — esto vacía la cartera", "sorties jusqu'à {} XMR — ceci vide le portefeuille", "Outputs bis {} XMR — dies leert die Wallet", "saídas até {} XMR — isto esvazia a carteira", "выходы до {} XMR — кошелёк опустеет", "输出至多 {} XMR — 钱包将清空", "{} XMR までの出力 — ウォレットが空に"]),
    ("everything unlocked — this empties the wallet", ["todo el disponible — esto vacía la cartera", "tout le disponible — ceci vide le portefeuille", "alles verfügbar — dies leert die Wallet", "todo o disponível — isto esvazia a carteira", "всё доступное — кошелёк опустеет", "全部可用 — 钱包将清空", "利用可能すべて — ウォレットが空に"]),
    ("Sweep — this empties {} · [enter] broadcasts", ["Vaciar — esto vacía {} · [enter] difunde", "Vider — ceci vide {} · [entrée] diffuse", "Leeren — dies leert {} · [enter] sendet", "Esvaziar — isto esvazia {} · [enter] transmite", "Вывести — {} опустеет · [enter] отправляет", "清空 — 这将清空 {} · [enter] 广播", "全額送金 — {} が空になります · [enter] で送信"]),
    ("Sweep — this spends one transaction's outputs · [enter] broadcasts", ["Vaciar — esto gasta las salidas de una transacción · [enter] difunde", "Vider — ceci dépense les sorties d'une transaction · [entrée] diffuse", "Leeren — dies gibt die Outputs einer Transaktion aus · [enter] sendet", "Esvaziar — isto gasta as saídas de uma transação · [enter] transmite", "Вывести — расходует выходы одной транзакции · [enter] отправляет", "清空 — 花费单个交易的输出 · [enter] 广播", "全額送金 — 1トランザクションの出力を消費 · [enter] で送信"]),
    ("all addresses", ["todas las direcciones", "toutes les adresses", "alle Adressen", "todos os endereços", "все адреса", "所有地址", "すべてのアドレス"]),
    ("everything unlocked on {} — this empties {}", ["todo el disponible en {} — esto vacía {}", "tout le disponible sur {} — ceci vide {}", "alles verfügbar auf {} — dies leert {}", "todo o disponível em {} — isto esvazia {}", "всё доступное на {} — {} опустеет", "{} 上全部可用 — 这将清空 {}", "{} の利用可能すべて — {} が空になります"]),
    ("main, N or account/minor — empty spends every address", ["main, N o cuenta/menor — vacío gasta todas las direcciones", "main, N ou compte/mineur — vide dépense toutes les adresses", "main, N oder Konto/Unter — leer gibt alle Adressen aus", "main, N ou conta/menor — vazio gasta todos os endereços", "main, N или account/minor — пусто расходует все адреса", "main、N 或 account/minor — 留空花费所有地址", "main、N または account/minor — 空なら全アドレスを消費"]),
    ("nothing left — only that transaction's outputs are spent", ["no queda nada — solo se gastan las salidas de esa transacción", "rien ne reste — seules les sorties de cette transaction sont dépensées", "nichts bleibt — nur die Outputs dieser Transaktion werden ausgegeben", "nada resta — apenas as saídas dessa transação são gastas", "ничего не остаётся — расходуются только выходы этой транзакции", "无剩余 — 仅花费该交易的输出", "残りなし — そのトランザクションの出力のみ消費"]),
    ("nothing left — {} is emptied", ["no queda nada — {} queda vacía", "rien ne reste — {} est vidée", "nichts bleibt — {} wird geleert", "nada resta — {} fica vazia", "ничего не остаётся — {} опустеет", "无剩余 — {} 已清空", "残りなし — {} は空になります"]),
    ("outputs from tx {}", ["salidas de tx {}", "sorties de la tx {}", "Outputs aus tx {}", "saídas da tx {}", "выходы из tx {}", "来自交易 {} 的输出", "tx {} の出力"]),
    ("outputs from tx {} on {}", ["salidas de tx {} en {}", "sorties de la tx {} sur {}", "Outputs aus tx {} auf {}", "saídas da tx {} em {}", "выходы из tx {} на {}", "tx {} 在 {} 上的输出", "tx {}（{}）の出力"]),
    ("outputs up to {} XMR on {} — this empties {}", ["salidas hasta {} XMR en {} — esto vacía {}", "sorties jusqu'à {} XMR sur {} — ceci vide {}", "Outputs bis {} XMR auf {} — dies leert {}", "saídas até {} XMR em {} — isto esvazia {}", "выходы до {} XMR на {} — {} опустеет", "至多 {} XMR 的 {} 输出 — 这将清空 {}", "{} XMR までの {} の出力 — {} が空になります"]),
    ("sweeps one transaction's outputs · enter review", ["vacía las salidas de una transacción · enter revisar", "vide les sorties d'une transaction · entrée vérifier", "leert die Outputs einer Transaktion · enter prüfen", "esvazia as saídas de uma transação · enter revisar", "выводит выходы одной транзакции · enter проверка", "清空单个交易的输出 · enter 复核", "1トランザクションの出力を送金 · enter 確認"]),
    ("{} XMR back to {}", ["{} XMR de vuelta a {}", "{} XMR de retour vers {}", "{} XMR zurück an {}", "{} XMR de volta para {}", "{} XMR обратно на {}", "{} XMR 返回 {}", "{} XMR を {} に戻す"]),
    ("{} {} · {} XMR — s on /outputs changes this", ["{} {} · {} XMR — s en /outputs lo cambia", "{} {} · {} XMR — s dans /outputs modifie", "{} {} · {} XMR — s in /outputs ändert das", "{} {} · {} XMR — s em /outputs altera isto", "{} {} · {} XMR — s в /outputs меняет", "{} {} · {} XMR — /outputs 中 s 可更改", "{} {} · {} XMR — /outputs の s で変更"]),
    ("output", ["salida", "sortie", "Output", "saída", "выход", "输出", "出力"]),
    ("outputs", ["salidas", "sorties", "Outputs", "saídas", "выходы", "输出", "出力"]),
    ("fill every row, then [enter] to review", ["rellena cada fila, luego [enter] para revisar", "remplissez chaque ligne, puis [entrée] pour vérifier", "jede Zeile füllen, dann [enter] prüfen", "preencha cada linha, depois [enter] para revisar", "заполните строки, затем [enter] для проверки", "填好每行后按 [enter] 复核", "全行を入力し [enter] で確認"]),
    ("fill the address, then [enter] to review the sweep", ["rellena la dirección, luego [enter] para revisar el vaciado", "remplissez l'adresse, puis [entrée] pour vérifier le vidage", "Adresse füllen, dann [enter] Leeren prüfen", "preencha o endereço, depois [enter] para revisar o esvaziamento", "заполните адрес, затем [enter] для проверки вывода", "填好地址后按 [enter] 复核清空", "アドレスを入力し [enter] で全額送金を確認"]),
    ("fill both fields, then [enter] to review", ["rellena ambos campos, luego [enter] para revisar", "remplissez les deux champs, puis [entrée] pour vérifier", "beide Felder füllen, dann [enter] prüfen", "preencha os dois campos, depois [enter] para revisar", "заполните оба поля, затем [enter] для проверки", "填好两项后按 [enter] 复核", "両項目を入力し [enter] で確認"]),
    ("sweeps every unlocked output · enter review", ["vacía cada salida disponible · enter revisar", "vide chaque sortie disponible · entrée vérifier", "leert jeden verfügbaren Output · enter prüfen", "esvazia cada saída disponível · enter revisar", "выводит все доступные выходы · enter проверка", "清空所有可用输出 · enter 复核", "利用可能な出力をすべて送金 · enter 確認"]),
    ("^A add row · ^D remove row · ↑↓ select · enter review", ["^A añadir fila · ^D quitar fila · ↑↓ elegir · enter revisar", "^A ajouter · ^D retirer · ↑↓ choisir · entrée vérifier", "^A Zeile · ^D entfernen · ↑↓ wählen · enter prüfen", "^A adicionar · ^D remover · ↑↓ escolher · enter revisar", "^A строка · ^D убрать · ↑↓ выбор · enter проверка", "^A 加行 · ^D 删行 · ↑↓ 选择 · enter 复核", "^A 行追加 · ^D 行削除 · ↑↓ 選択 · enter 確認"]),
    ("still backfilling — sends unlock when history is complete", ["aún rellenando — los envíos se abren cuando el historial esté completo", "remplissage en cours — les envois s'ouvrent quand l'historique est complet", "lädt noch nach — Senden wird frei, wenn die Historie vollständig ist", "ainda preenchendo — envios liberam quando o histórico estiver completo", "идёт догрузка — отправка откроется после полной истории", "仍在补齐 — 历史完整后可发送", "補完中 — 履歴が揃うと送金可能"]),
    ("{} XMR — kept out of automatic sends and sweeps", ["{} XMR — fuera de envíos y vaciados automáticos", "{} XMR — exclu des envois et vidages automatiques", "{} XMR — von automatischem Senden und Leeren ausgenommen", "{} XMR — fora de envios e esvaziamentos automáticos", "{} XMR — исключено из автоотправки и вывода", "{} XMR — 不参与自动发送与清空", "{} XMR — 自動送金・全額送金から除外"]),
    ("+{} more", ["+{} más", "+{} de plus", "+{} weitere", "+{} a mais", "+{} ещё", "还有 {} 个", "他 {} 件"]),
    ("n hands out a subaddress — one per payer", ["n entrega una subdirección — una por pagador", "n délivre une sous-adresse — une par payeur", "n vergibt eine Subadresse — eine pro Zahler", "n entrega um subendereço — um por pagador", "n выдаёт субадрес — по одному на плательщика", "n 发放子地址 — 每位付款人一个", "n でサブアドレス発行 — 支払者ごとに1つ"]),
    ("{known} handed out — ↓ for the newest", ["{known} entregadas — ↓ para la más nueva", "{known} délivrées — ↓ pour la plus récente", "{known} vergeben — ↓ für die neueste", "{known} entregues — ↓ para a mais nova", "{known} выдано — ↓ к новейшему", "已发放 {known} 个 — ↓ 查看最新", "{known} 件発行済み — ↓ で最新へ"]),
    ("{known} addresses — ↓ for the newest", ["{known} direcciones — ↓ para la más nueva", "{known} adresses — ↓ pour la plus récente", "{known} Adressen — ↓ für die neueste", "{known} endereços — ↓ para o mais novo", "{known} адресов — ↓ к новейшему", "{known} 个地址 — ↓ 查看最新", "{known} アドレス — ↓ で最新へ"]),
    ("{shown} of {known} handed out", ["{shown} de {known} entregadas", "{shown} sur {known} délivrées", "{shown} von {known} vergeben", "{shown} de {known} entregues", "{shown} из {known} выдано", "已发放 {shown}/{known}", "{shown}/{known} 発行済み"]),
    ("{shown} of {known} addresses", ["{shown} de {known} direcciones", "{shown} sur {known} adresses", "{shown} von {known} Adressen", "{shown} de {known} endereços", "{shown} из {known} адресов", "{shown}/{known} 个地址", "{shown}/{known} アドレス"]),
    ("{shown} of {known} addresses · {issued} handed out", ["{shown} de {known} direcciones · {issued} entregadas", "{shown} sur {known} adresses · {issued} délivrées", "{shown} von {known} Adressen · {issued} vergeben", "{shown} de {known} endereços · {issued} entregues", "{shown} из {known} адресов · {issued} выдано", "{shown}/{known} 个地址 · 已发放 {issued}", "{shown}/{known} アドレス · {issued} 発行済み"]),
    ("no room for the QR here", ["no hay espacio para el QR aquí", "pas de place pour le QR ici", "kein Platz für den QR hier", "sem espaço para o QR aqui", "для QR нет места", "此处无空间显示二维码", "QR を表示する余白なし"]),
    ("{} rows tall, {} needed", ["{} filas de alto, {} necesarias", "{} lignes de haut, {} requises", "{} Zeilen hoch, {} nötig", "{} linhas de altura, {} necessárias", "{} строк, нужно {}", "高 {} 行，需要 {} 行", "{} 行、必要 {} 行"]),
    ("c copies the payment link", ["c copia el enlace de pago", "c copie le lien de paiement", "c kopiert den Zahlungslink", "c copia o link de pagamento", "c копирует ссылку на оплату", "c 复制付款链接", "c で支払リンクをコピー"]),
    ("c copies the address", ["c copia la dirección", "c copie l'adresse", "c kopiert die Adresse", "c copia o endereço", "c копирует адрес", "c 复制地址", "c でアドレスをコピー"]),
    ("^c copies the address", ["^c copia la dirección", "^c copie l'adresse", "^c kopiert die Adresse", "^c copia o endereço", "^c копирует адрес", "^c 复制地址", "^c でアドレスをコピー"]),
    ("balance provisional — older history still scanning", ["saldo provisional — aún escaneando historial antiguo", "solde provisoire — historique ancien en cours d'analyse", "Guthaben vorläufig — alte Historie wird noch gescannt", "saldo provisório — ainda varrendo histórico antigo", "баланс предварительный — старая история ещё сканируется", "余额暂定 — 仍在扫描旧记录", "残高は暫定 — 過去履歴をスキャン中"]),
    ("not installed — s installs it", ["sin instalar — s lo instala", "non installé — s l'installe", "nicht installiert — s installiert", "não instalado — s instala", "не установлено — s установит", "未安装 — s 安装", "未インストール — s で導入"]),
    ("running — s reports it", ["en marcha — s lo reporta", "en marche — s le signale", "läuft — s meldet es", "em execução — s reporta", "работает — s сообщит", "运行中 — s 报告", "稼働中 — s で報告"]),
    ("enabled, stopped — s reports it", ["habilitado, detenido — s lo reporta", "activé, arrêté — s le signale", "aktiviert, gestoppt — s meldet es", "ativado, parado — s reporta", "включено, остановлено — s сообщит", "已启用，已停止 — s 报告", "有効・停止中 — s で報告"]),
    ("installed, disabled — s reports it", ["instalado, deshabilitado — s lo reporta", "installé, désactivé — s le signale", "installiert, deaktiviert — s meldet es", "instalado, desativado — s reporta", "установлено, отключено — s сообщит", "已安装，未启用 — s 报告", "導入済み・無効 — s で報告"]),
    ("cuprated does not count peers yet — see the log below", ["cuprated aún no cuenta pares — mira el registro abajo", "cuprated ne compte pas encore les pairs — voir le journal", "cuprated zählt Peers noch nicht — siehe Log unten", "cuprated ainda não conta pares — veja o log abaixo", "cuprated пока не считает пиры — см. журнал", "cuprated 暂无对等节点统计 — 见下方日志", "cuprated はピア数を未集計 — 下のログ参照"]),
    ("its rpc has not given a height yet", ["su rpc aún no da una altura", "son rpc n'a pas encore donné de hauteur", "seine RPC liefert noch keine Höhe", "seu rpc ainda não deu altura", "его rpc ещё не дал высоту", "其 rpc 尚未返回高度", "rpc が未だ高さを返しません"]),
    ("the wallet keeps its node until this one catches up (stagenet first)", ["la cartera mantiene su nodo hasta que este se ponga al día (stagenet primero)", "le portefeuille garde son nœud jusqu'à ce que celui-ci rattrape (stagenet d'abord)", "die Wallet behält ihren Knoten, bis dieser aufholt (erst Stagenet)", "a carteira mantém seu nó até este alcançar (stagenet primeiro)", "кошелёк держит свой узел, пока этот не догонит (сначала stagenet)", "钱包会保留原节点，直到此节点同步完成（先 stagenet）", "このノードが追いつくまでウォレットは元のノードを使用（stagenet 優先）"]),
    ("a public node may refuse mining rpcs — use your own with /local", ["un nodo público puede rechazar rpc de minería — usa el tuyo con /local", "un nœud public peut refuser les rpc de minage — utilisez le vôtre avec /local", "ein öffentlicher Knoten kann Mining-RPC ablehnen — eigener mit /local", "um nó público pode recusar rpc de mineração — use o seu com /local", "публичный узел может отклонить rpc майнинга — свой через /local", "公共节点可能拒绝挖矿 rpc — 用 /local 自建", "公開ノードは採掘 rpc を拒否する場合あり — /local で自前のノードを"]),
    ("asks for", ["pide", "demande", "fordert", "pede", "запрашивает", "请求", "要求額"]),
    ("empty clears the request", ["vacío borra la solicitud", "vide efface la demande", "leer löscht die Anfrage", "vazio limpa a solicitação", "пусто сбрасывает запрос", "留空则清除请求", "空欄でリクエスト解除"]),
    ("not an amount yet", ["aún no es un importe", "pas encore un montant", "noch kein Betrag", "ainda não é um valor", "пока не сумма", "尚不是金额", "まだ金額ではない"]),
    ("no room for the QR in this window", ["no hay espacio para el QR en esta ventana", "pas de place pour le QR dans cette fenêtre", "kein Platz für den QR in diesem Fenster", "sem espaço para o QR nesta janela", "в этом окне нет места для QR", "此窗口无空间显示二维码", "この画面に QR の余白なし"]),
    ("sets it", ["lo fija", "le fixe", "setzt ihn", "fixa", "задаёт", "设定", "設定"]),
    ("cancels", ["cancela", "annule", "bricht ab", "cancela", "отменяет", "取消", "取消"]),
    ("picks the address", ["elige la dirección", "choisit l'adresse", "wählt die Adresse", "escolhe o endereço", "выбирает адрес", "选择地址", "アドレスを選択"]),
    ("set", ["fijar", "fixer", "setzen", "fixar", "задать", "设定", "設定"]),
    ("cancel", ["cancelar", "annuler", "abbrechen", "cancelar", "отмена", "取消", "取消"]),
    ("scan to pay", ["escanea para pagar", "scannez pour payer", "zum Zahlen scannen", "escaneie para pagar", "сканируйте для оплаты", "扫码支付", "スキャンして支払"]),
    ("no room for the QR", ["no hay espacio para el QR", "pas de place pour le QR", "kein Platz für den QR", "sem espaço para o QR", "нет места для QR", "无空间显示二维码", "QR の余白なし"]),
    ("{} rows, {} needed", ["{} filas, {} necesarias", "{} lignes, {} requises", "{} Zeilen, {} nötig", "{} linhas, {} necessárias", "{} строк, нужно {}", "{} 行，需要 {} 行", "{} 行、必要 {} 行"]),
    ("tips", ["propina", "pourboire", "Trinkgeld", "gorjeta", "чаевые", "打赏", "チップ"]),
    ("type an amount in XMR or fiat", ["escribe un importe en XMR o fiat", "tapez un montant en XMR ou en fiat", "Betrag in XMR oder Fiat tippen", "digite um valor em XMR ou fiat", "введите сумму в XMR или фиатной валюте", "输入 XMR 或法币金额", "XMR または法定通貨の金額を入力"]),
    ("a tip keeps the app free", ["una propina mantiene la app gratis", "un pourboire garde l'app gratuite", "ein Trinkgeld hält die App kostenlos", "uma gorjeta mantém o app grátis", "чаевые помогают держать приложение бесплатным", "打赏让应用保持免费", "チップでアプリは無料に"]),
    ("review the tip", ["revisar la propina", "vérifier le pourboire", "Trinkgeld prüfen", "revisar a gorjeta", "проверить чаевые", "复核打赏", "チップを確認"]),
    ("copy address", ["copiar dirección", "copier l'adresse", "Adresse kopieren", "copiar endereço", "копировать адрес", "复制地址", "アドレスをコピー"]),
    ("scan to tip", ["escanea para dar propina", "scannez pour donner", "zum Trinkgeld scannen", "escaneie para dar gorjeta", "сканируйте для чаевых", "扫码打赏", "スキャンしてチップ"]),
    ("enter re-encrypts the file · esc cancels", ["enter recifra el archivo · esc cancela", "entrée rechiffre le fichier · esc annule", "enter verschlüsselt neu · esc bricht ab", "enter recifra o arquivo · esc cancela", "enter перешифрует файл · esc отмена", "enter 重新加密文件 · esc 取消", "enter で再暗号化 · esc 取消"]),
    ("enter reveals them · esc cancels", ["enter las muestra · esc cancela", "entrée les révèle · esc annule", "enter zeigt sie · esc bricht ab", "enter revela · esc cancela", "enter покажет · esc отмена", "enter 显示 · esc 取消", "enter で表示 · esc 取消"]),
    ("c copies  ·  enter or esc puts the words away", ["c copia  ·  enter o esc oculta las palabras", "c copie  ·  entrée ou esc les cache", "c kopiert  ·  enter oder esc blendet aus", "c copia  ·  enter ou esc esconde", "c копирует  ·  enter или esc скрывает", "c 复制  ·  enter 或 esc 收起", "c でコピー  ·  enter もしくは esc で閉じる"]),
    ("no wallet files yet — /create one", ["aún no hay archivos de cartera — /create uno", "aucun fichier de portefeuille — /create pour en créer un", "noch keine Wallet-Dateien — mit /create anlegen", "ainda sem arquivos de carteira — /create um", "файлов кошелька нет — создайте через /create", "尚无钱包文件 — 用 /create 创建", "ウォレットファイルなし — /create で作成"]),
    ("asset and chain", ["activo y cadena", "actif et chaîne", "Asset und Chain", "ativo e rede", "актив и сеть", "资产与链", "資産とチェーン"]),
    (" {}/{} · enter take · ↑↓ move · {}", [" {}/{} · enter tomar · ↑↓ mover · {}", " {}/{} · entrée prendre · ↑↓ déplacer · {}", " {}/{} · enter übernehmen · ↑↓ bewegen · {}", " {}/{} · enter pegar · ↑↓ mover · {}", " {}/{} · enter взять · ↑↓ движение · {}", " {}/{} · enter 采用 · ↑↓ 移动 · {}", " {}/{} · enter 決定 · ↑↓ 移動 · {}"]),
    (" {}/{} · enter take · ↑↓ move · esc close", [" {}/{} · enter tomar · ↑↓ mover · esc cerrar", " {}/{} · entrée prendre · ↑↓ déplacer · esc fermer", " {}/{} · enter übernehmen · ↑↓ bewegen · esc schließen", " {}/{} · enter pegar · ↑↓ mover · esc fechar", " {}/{} · enter взять · ↑↓ движение · esc закрыть", " {}/{} · enter 采用 · ↑↓ 移动 · esc 关闭", " {}/{} · enter 決定 · ↑↓ 移動 · esc 閉じる"]),
    // Help card descriptions.
    ("commands and panes", ["comandos y paneles", "commandes et panneaux", "Befehle und Panels", "comandos e painéis", "команды и панели", "命令与面板", "コマンドとペイン"]),
    ("same palette", ["misma paleta", "même palette", "gleiche Palette", "mesma paleta", "та же палитра", "同一面板", "同じパレット"]),
    ("next field", ["siguiente campo", "champ suivant", "nächstes Feld", "próximo campo", "следующее поле", "下一字段", "次の項目"]),
    ("previous field", ["campo anterior", "champ précédent", "voriges Feld", "campo anterior", "предыдущее поле", "上一字段", "前の項目"]),
    ("move selection", ["mover selección", "déplacer la sélection", "Auswahl bewegen", "mover seleção", "двигать выбор", "移动选择", "選択を移動"]),
    ("page", ["página", "page", "Seite", "página", "страница", "翻页", "ページ"]),
    ("act on selection", ["actuar en la selección", "agir sur la sélection", "auf Auswahl wirken", "agir na seleção", "действовать на выбор", "作用于所选", "選択に実行"]),
    ("copy address / hash", ["copiar dirección / hash", "copier adresse / hash", "Adresse / Hash kopieren", "copiar endereço / hash", "копировать адрес / хэш", "复制地址 / 哈希", "アドレス / ハッシュをコピー"]),
    ("back to balance", ["volver al saldo", "retour au solde", "zurück zum Guthaben", "voltar ao saldo", "назад к балансу", "返回余额", "残高に戻る"]),
    ("quit", ["salir", "quitter", "beenden", "sair", "выход", "退出", "終了"]),
    ("select · again opens", ["seleccionar · otra vez abre", "sélectionner · rouvre", "wählen · erneut öffnet", "selecionar · abre de novo", "выбрать · ещё раз открыть", "选择 · 再点打开", "選択 · 再度で開く"]),
    ("scroll the list", ["desplazar la lista", "faire défiler la liste", "Liste scrollen", "rolar a lista", "прокрутить список", "滚动列表", "リストをスクロール"]),
    ("click sorts · again flips", ["clic ordena · otra vez invierte", "clic trie · encore inverse", "Klick sortiert · erneut dreht", "clique ordena · de novo inverte", "клик сортирует · ещё раз меняет", "点击排序 · 再点反向", "クリックで並替 · 再度で反転"]),
    ("same, from the prompt", ["igual, desde el prompt", "idem, depuis l'invite", "gleich, aus der Eingabe", "igual, pelo prompt", "то же из строки", "同样，从提示行", "プロンプトから同じ"]),
    ("new receive address", ["nueva dirección de cobro", "nouvelle adresse de réception", "neue Empfangsadresse", "novo endereço de recebimento", "новый адрес получения", "新收款地址", "新規受取アドレス"]),
    ("ask for an amount", ["pedir un importe", "demander un montant", "Betrag anfordern", "pedir um valor", "запросить сумму", "请求金额", "金額を請求"]),
    ("switch receive address", ["cambiar dirección de cobro", "changer d'adresse de réception", "Empfangsadresse wechseln", "trocar endereço de recebimento", "сменить адрес получения", "切换收款地址", "受取アドレス切替"]),
    ("name the receive address", ["nombrar la dirección de cobro", "nommer l'adresse de réception", "Empfangsadresse benennen", "nomear o endereço de recebimento", "назвать адрес получения", "命名收款地址", "受取アドレスに名前"]),
    ("address book", ["agenda", "carnet d'adresses", "Adressbuch", "agenda", "адресная книга", "地址簿", "アドレス帳"]),
    ("add · rm · list", ["add · rm · list", "add · rm · list", "add · rm · list", "add · rm · list", "add · rm · list", "add · rm · list", "add · rm · list"]),
    ("re-test nodes", ["reprobar nodos", "retester les nœuds", "Knoten erneut testen", "retestar nós", "перепроверить узлы", "重测节点", "ノード再テスト"]),
    ("connect to the highlight", ["conectar al resaltado", "connecter à la ligne", "mit Markierung verbinden", "conectar ao destaque", "подключиться к выбранному", "连接到所选", "選択行に接続"]),
    ("lock now", ["bloquear ahora", "verrouiller", "jetzt sperren", "trancar agora", "заблокировать", "立即锁定", "今すぐロック"]),
    ("close to wallet list", ["cerrar a la lista de carteras", "fermer vers la liste des portefeuilles", "zur Wallet-Liste schließen", "fechar para a lista de carteiras", "закрыть к списку кошельков", "关闭到钱包列表", "ウォレット一覧へ閉じる"]),
    ("idle limit, 0 = off", ["límite inactivo, 0 = no", "limite d'inactivité, 0 = non", "Inaktivitätslimit, 0 = aus", "limite inativo, 0 = não", "лимит простоя, 0 = выкл", "空闲上限，0 = 关闭", "アイドル制限、0 = オフ"]),
    ("empty the wallet", ["vaciar la cartera", "vider le portefeuille", "Wallet leeren", "esvaziar a carteira", "опустошить кошелёк", "清空钱包", "ウォレットを空に"]),
    ("only small outputs", ["solo salidas pequeñas", "seulement petites sorties", "nur kleine Outputs", "só saídas pequenas", "только мелкие выходы", "仅小额输出", "小口の出力のみ"]),
    ("find a fiat currency", ["buscar una moneda fiat", "chercher une devise fiat", "Fiat-Währung suchen", "buscar uma moeda fiat", "найти фиат", "查找法币", "法定通貨を検索"]),
    ("pin / sort the match", ["fijar / ordenar el resultado", "épingler / trier", "Treffer pinnen / sortieren", "fixar / ordenar", "закрепить / сортировать", "固定 / 排序结果", "固定 / 並替"]),
    ("create a wallet", ["crear una cartera", "créer un portefeuille", "Wallet erstellen", "criar uma carteira", "создать кошелёк", "创建钱包", "ウォレットを作成"]),
    ("rename — needs password", ["renombrar — pide contraseña", "renommer — mot de passe", "umbenennen — Passwort nötig", "renomear — pede senha", "переименовать — пароль", "重命名 — 需要密码", "名前変更 — パスワード必要"]),
    ("delete — needs password", ["borrar — pide contraseña", "supprimer — mot de passe", "löschen — Passwort nötig", "excluir — pede senha", "удалить — нужен пароль", "删除 — 需要密码", "削除 — パスワード必要"]),
    ("a name not listed", ["un nombre no listado", "un nom non listé", "ein Name nicht gelistet", "um nome não listado", "имя не в списке", "未列出的名称", "一覧にない名前"]),
    ("recover from seed", ["recuperar desde semilla", "récupérer depuis la graine", "aus Seed wiederherstellen", "recuperar da semente", "восстановить из сида", "从种子恢复", "シードから復元"]),
    ("pick a daemon", ["elegir un nodo", "choisir un nœud", "Daemon wählen", "escolher um nó", "выбрать узел", "选择节点", "デーモンを選ぶ"]),
    ("pick a wallet", ["elegir una cartera", "choisir un portefeuille", "Wallet wählen", "escolher uma carteira", "выбрать кошелёк", "选择钱包", "ウォレットを選ぶ"]),
    ("unlock it", ["abrirla", "le déverrouiller", "entsperren", "destrancá-la", "разблокировать", "解锁", "ロック解除"]),
    ("back", ["volver", "retour", "zurück", "voltar", "назад", "返回", "戻る"]),
    (" name sub {}: ", [" nombre sub {}: ", " nom sous {}: ", " Name Sub {}: ", " nome sub {}: ", " имя суб {}: ", " 名称 子 {}: ", " 名前 サブ {}: "]),
    (" name coin: ", [" nombre moneda: ", " nom pièce: ", " Name Coin: ", " nome moeda: ", " имя монеты: ", " 名称币种: ", " 名前 コイン: "]),
    // Palette command descriptions (the command token stays untranslated).
    ("new wallet", ["nueva cartera", "nouveau portefeuille", "neue Wallet", "nova carteira", "новый кошелёк", "新钱包", "新規ウォレット"]),
    ("restore from seed", ["restaurar desde semilla", "restaurer depuis la graine", "aus Seed wiederherstellen", "restaurar da semente", "восстановить из сида", "从种子恢复", "シードから復元"]),
    ("open wallet file — /open [name]", ["abrir archivo — /open [nombre]", "ouvrir un fichier — /open [nom]", "Wallet-Datei öffnen — /open [Name]", "abrir arquivo — /open [nome]", "открыть файл — /open [имя]", "打开钱包文件 — /open [名称]", "ウォレットを開く — /open [名前]"]),
    ("delete a wallet file — /rm <name> (asks for the password)", ["borrar archivo — /rm <nombre> (pide la contraseña)", "supprimer un fichier — /rm <nom> (demande le mot de passe)", "Wallet-Datei löschen — /rm <Name> (fragt nach dem Passwort)", "excluir arquivo — /rm <nome> (pede a senha)", "удалить файл — /rm <имя> (спросит пароль)", "删除钱包文件 — /rm <名称>（要求输入密码）", "ファイル削除 — /rm <名前>（パスワードを確認）"]),
    ("rename a wallet file — /rename <old> <new> (asks for the password)", ["renombrar archivo — /rename <viejo> <nuevo> (pide la contraseña)", "renommer un fichier — /rename <ancien> <nouveau> (demande le mot de passe)", "Wallet-Datei umbenennen — /rename <alt> <neu> (fragt nach dem Passwort)", "renomear arquivo — /rename <antigo> <novo> (pede a senha)", "переименовать файл — /rename <старое> <новое> (спросит пароль)", "重命名钱包 — /rename <旧> <新>（要求输入密码）", "ファイル名変更 — /rename <旧> <新>（パスワードを確認）"]),
    ("pay someone — /send [amount] [address] [from <subaddress>], /send + for several", ["pagar — /send [importe] [dirección] [from <subdirección>], /send + para varios", "payer — /send [montant] [adresse] [from <sous-adresse>], /send + pour plusieurs", "zahlen — /send [Betrag] [Adresse] [from <Subadresse>], /send + für mehrere", "pagar — /send [valor] [endereço] [from <subendereço>], /send + para vários", "оплатить — /send [сумма] [адрес] [from <субадрес>], /send + для нескольких", "付款 — /send [金额] [地址] [from <子地址>]，/send + 多笔", "支払 — /send [金額] [アドレス] [from <サブアドレス>]、/send + で複数"]),
    ("empty an address to one address — /sweep <address> [below <xmr>] [tx <txid>] [from <subaddress>]", ["vaciar a una dirección — /sweep <dirección> [below <xmr>] [tx <txid>] [from <subdirección>]", "vider vers une adresse — /sweep <adresse> [below <xmr>] [tx <txid>] [from <sous-adresse>]", "Wallet an eine Adresse leeren — /sweep <Adresse> [below <xmr>] [tx <txid>] [from <Subadresse>]", "esvaziar para um endereço — /sweep <endereço> [below <xmr>] [tx <txid>] [from <subendereço>]", "вывести на адрес — /sweep <адрес> [below <xmr>] [tx <txid>] [from <субадрес>]", "清空到一个地址 — /sweep <地址> [below <xmr>] [tx <txid>] [from <子地址>]", "1つのアドレスへ全額送金 — /sweep <アドレス> [below <xmr>] [tx <txid>] [from <サブアドレス>]"]),
    ("coins: freeze one, pick the ones a send spends — /outputs", ["monedas: congelar, elegir para enviar — /outputs", "pièces : geler, choisir pour l'envoi — /outputs", "Coins: einfrieren, zum Senden wählen — /outputs", "moedas: congelar, escolher para envio — /outputs", "монеты: заморозить, выбрать для отправки — /outputs", "币：冻结、选择发送 — /outputs", "コイン: 凍結・送金に選択 — /outputs"]),
    ("address + QR — /receive [new|main|N]", ["dirección + QR — /receive [new|main|N]", "adresse + QR — /receive [new|main|N]", "Adresse + QR — /receive [new|main|N]", "endereço + QR — /receive [new|main|N]", "адрес + QR — /receive [new|main|N]", "地址 + 二维码 — /receive [new|main|N]", "アドレス + QR — /receive [new|main|N]"]),
    ("ask for an amount — /request [amount] opens the card (a)", ["pedir un importe — /request [amount] abre la tarjeta (a)", "demander un montant — /request [amount] ouvre la carte (a)", "Betrag anfordern — /request [amount] öffnet die Karte (a)", "pedir um valor — /request [amount] abre o cartão (a)", "запросить сумму — /request [amount] откроет карточку (a)", "请求金额 — /request [amount] 打开卡片（a）", "金額を請求 — /request [amount] でカード表示（a）"]),
    ("instant exchange — cyphergoat or ghostswap (g on /swap)", ["intercambio instantáneo — cyphergoat o ghostswap (g en /swap)", "échange instantané — cyphergoat ou ghostswap (g sur /swap)", "sofortiger Tausch — cyphergoat oder ghostswap (g auf /swap)", "troca instantânea — cyphergoat ou ghostswap (g em /swap)", "мгновенный обмен — cyphergoat или ghostswap (g в /swap)", "即时兑换 — cyphergoat 或 ghostswap（/swap 中按 g）", "即時交換 — cyphergoat か ghostswap（/swap で g）"]),
    ("tip the project — /donate [amount] (a normal send)", ["apoyar el proyecto — /donate [amount] (un envío normal)", "soutenir le projet — /donate [amount] (envoi normal)", "Projekt unterstützen — /donate [amount] (normales Senden)", "apoiar o projeto — /donate [amount] (envio normal)", "поддержать проект — /donate [amount] (обычная отправка)", "支持项目 — /donate [amount]（普通发送）", "プロジェクト支援 — /donate [amount]（通常送金）"]),
    ("daemons — /connect [label | url | local] (aliases: /node, /nodes)", ["nodos — /connect [etiqueta | url | local] (alias: /node, /nodes)", "nœuds — /connect [label | url | local] (alias : /node, /nodes)", "Daemons — /connect [Label | URL | local] (Alias: /node, /nodes)", "nós — /connect [nome | url | local] (apelidos: /node, /nodes)", "узлы — /connect [метка | url | local] (алиасы: /node, /nodes)", "节点 — /connect [名称 | url | local]（别名 /node、/nodes）", "デーモン — /connect [名前 | url | local]（別名 /node, /nodes）"]),
    ("the node this app can run itself — /local (state, height, log)", ["el nodo que esta app puede correr — /local (estado, altura, registro)", "le nœud que l'app peut lancer — /local (état, hauteur, journal)", "der Knoten, den diese App starten kann — /local (Status, Höhe, Log)", "o nó que este app pode rodar — /local (estado, altura, log)", "узел, который запускает приложение — /local (статус, высота, журнал)", "应用自带的节点 — /local（状态、高度、日志）", "アプリが起動できるノード — /local（状態・高さ・ログ）"]),
    ("run the local node under systemd — /service [install|remove|status]", ["correr el nodo bajo systemd — /service [install|remove|status]", "lancer le nœud sous systemd — /service [install|remove|status]", "lokalen Knoten unter systemd starten — /service [install|remove|status]", "rodar o nó sob systemd — /service [install|remove|status]", "запустить узел под systemd — /service [install|remove|status]", "以 systemd 运行本地节点 — /service [install|remove|status]", "systemd でローカルノードを実行 — /service [install|remove|status]"]),
    ("solo-mine to this wallet — /miner [threads] (enter start/stop)", ["minar en solitario — /miner [hilos] (enter iniciar/parar)", "miner en solo — /miner [threads] (entrée démarrer/arrêter)", "Solo-Mining — /miner [Threads] (enter start/stop)", "minerar sozinho — /miner [threads] (enter iniciar/parar)", "соло-майнинг — /miner [потоки] (enter старт/стоп)", "单体挖矿 — /miner [线程]（enter 开始/停止）", "ソロ採掘 — /miner [スレッド]（enter 開始/停止）"]),
    ("show / switch network — /network [mainnet|stagenet|testnet]", ["ver / cambiar red — /network [mainnet|stagenet|testnet]", "voir / changer de réseau — /network [mainnet|stagenet|testnet]", "Netz zeigen / wechseln — /network [mainnet|stagenet|testnet]", "ver / trocar rede — /network [mainnet|stagenet|testnet]", "показать / сменить сеть — /network [mainnet|stagenet|testnet]", "查看 / 切换网络 — /network [mainnet|stagenet|testnet]", "ネットワーク表示 / 切替 — /network [mainnet|stagenet|testnet]"]),
    ("colour scheme — /theme opens the picker, /theme <name> sets", ["tema — /theme abre la lista, /theme <nombre> fija", "thème — /theme ouvre la liste, /theme <nom> applique", "Farbschema — /theme öffnet die Liste, /theme <Name> setzt", "tema — /theme abre a lista, /theme <nome> define", "тема — /theme откроет список, /theme <имя> задаст", "配色 — /theme 打开列表，/theme <名称> 设定", "配色 — /theme で一覧、/theme <名前> で設定"]),
    ("UI language — /lang [en|es|fr|de|pt|ru|zh|ja]", ["idioma — /lang [en|es|fr|de|pt|ru|zh|ja]", "langue — /lang [en|es|fr|de|pt|ru|zh|ja]", "Sprache — /lang [en|es|fr|de|pt|ru|zh|ja]", "idioma — /lang [en|es|fr|de|pt|ru|zh|ja]", "язык — /lang [en|es|fr|de|pt|ru|zh|ja]", "语言 — /lang [en|es|fr|de|pt|ru|zh|ja]", "言語 — /lang [en|es|fr|de|pt|ru|zh|ja]"]),
    ("settings — /set theme|fiat|lock|sound|tor|local|swap|failover <value>", ["ajustes — /set theme|fiat|lock|sound|tor|local|swap|failover <valor>", "réglages — /set theme|fiat|lock|sound|tor|local|swap|failover <valeur>", "Einstellungen — /set theme|fiat|lock|sound|tor|local|swap|failover <Wert>", "ajustes — /set theme|fiat|lock|sound|tor|local|swap|failover <valor>", "настройки — /set theme|fiat|lock|sound|tor|local|swap|failover <значение>", "设置 — /set theme|fiat|lock|sound|tor|local|swap|failover <值>", "設定 — /set theme|fiat|lock|sound|tor|local|swap|failover <値>"]),
    ("route daemons and swaps through tor — /tor [on|off|only]", ["enrutar nodos e intercambios por tor — /tor [on|off|only]", "router nœuds et échanges via tor — /tor [on|off|only]", "Knoten und Tausche über tor — /tor [on|off|only]", "rotear nós e trocas via tor — /tor [on|off|only]", "узлы и обмены через tor — /tor [on|off|only]", "节点与兑换走 tor — /tor [on|off|only]", "ノードと交換を tor 経由 — /tor [on|off|only]"]),
    ("quote currency — /fiat opens the list, /fiat <code|off> sets", ["moneda de cotización — /fiat abre la lista, /fiat <código|off> fija", "devise de cotation — /fiat ouvre la liste, /fiat <code|off> applique", "Kurswährung — /fiat öffnet die Liste, /fiat <Code|off> setzt", "moeda de cotação — /fiat abre a lista, /fiat <código|off> define", "валюта котировок — /fiat откроет список, /fiat <код|off> задаст", "计价货币 — /fiat 打开列表，/fiat <代码|off> 设定", "表示通貨 — /fiat で一覧、/fiat <コード|off> で設定"]),
    ("play the receive cue — /sound", ["reproducir el aviso de cobro — /sound", "jouer le son de réception — /sound", "Empfangston abspielen — /sound", "tocar o som de recebimento — /sound", "проиграть звук получения — /sound", "播放收款提示音 — /sound", "受取音を再生 — /sound"]),
    ("hide amounts, balances and addresses — s", ["ocultar importes, saldos y direcciones — s", "masquer montants, soldes et adresses — s", "Beträge, Guthaben und Adressen verbergen — s", "ocultar valores, saldos e endereços — s", "скрыть суммы, балансы и адреса — s", "隐藏金额、余额和地址 — s", "金額・残高・アドレスを隠す — s"]),
    ("show the 25-word seed again — /seed (asks for the password)", ["ver la semilla de 25 palabras — /seed (pide la contraseña)", "revoir la graine de 25 mots — /seed (demande le mot de passe)", "25-Wörter-Seed erneut zeigen — /seed (fragt nach Passwort)", "ver a semente de 25 palavras — /seed (pede a senha)", "показать сид из 25 слов — /seed (спросит пароль)", "再次查看 25 词种子 — /seed（需密码）", "25単語のシードを再表示 — /seed（パスワード要求）"]),
    ("re-encrypt the wallet file — /password", ["recifrar el archivo — /password", "rechiffrer le fichier — /password", "Wallet-Datei neu verschlüsseln — /password", "recifrar o arquivo — /password", "перешифровать файл — /password", "重新加密钱包文件 — /password", "ファイルを再暗号化 — /password"]),
    ("drop the keys, keep the wallet file — ⌃L", ["soltar las llaves, conservar el archivo — ⌃L", "lâcher les clés, garder le fichier — ⌃L", "Schlüssel löschen, Datei behalten — ⌃L", "soltar as chaves, manter o arquivo — ⌃L", "сбросить ключи, файл оставить — ⌃L", "丢弃密钥，保留文件 — ⌃L", "鍵を破棄しファイルは保持 — ⌃L"]),
    ("close the wallet to the wallet list — w / ⌃W", ["cerrar la cartera a la lista — w / ⌃W", "fermer le portefeuille vers la liste — w / ⌃W", "Wallet schließen zur Liste — w / ⌃W", "fechar a carteira para a lista — w / ⌃W", "закрыть кошелёк к списку — w / ⌃W", "关闭钱包回到列表 — w / ⌃W", "ウォレットを閉じて一覧へ — w / ⌃W"]),
    ("activity order — /sort [date|amount|fiat|address|direction] [asc|desc]", ["orden de actividad — /sort [date|amount|fiat|address|direction] [asc|desc]", "ordre de l'activité — /sort [date|amount|fiat|address|direction] [asc|desc]", "Aktivitätsreihenfolge — /sort [date|amount|fiat|address|direction] [asc|desc]", "ordem da atividade — /sort [date|amount|fiat|address|direction] [asc|desc]", "порядок операций — /sort [date|amount|fiat|address|direction] [asc|desc]", "活动排序 — /sort [date|amount|fiat|address|direction] [asc|desc]", "履歴の並び — /sort [date|amount|fiat|address|direction] [asc|desc]"]),
    ("fee priority — /fee [low|normal|elevated|priority]", ["prioridad de comisión — /fee [low|normal|elevated|priority]", "priorité des frais — /fee [low|normal|elevated|priority]", "Gebührenpriorität — /fee [low|normal|elevated|priority]", "prioridade da taxa — /fee [low|normal|elevated|priority]", "приоритет комиссии — /fee [low|normal|elevated|priority]", "手续费优先级 — /fee [low|normal|elevated|priority]", "手数料の優先度 — /fee [low|normal|elevated|priority]"]),
    ("check a tx key — /check <txid> <tx key> <address>", ["verificar una clave tx — /check <txid> <clave tx> <dirección>", "vérifier une clé tx — /check <txid> <clé tx> <adresse>", "TX-Schlüssel prüfen — /check <txid> <tx key> <Adresse>", "verificar uma chave tx — /check <txid> <chave tx> <endereço>", "проверить ключ tx — /check <txid> <ключ tx> <адрес>", "校验交易密钥 — /check <txid> <交易密钥> <地址>", "tx キーを確認 — /check <txid> <tx キー> <アドレス>"]),
    ("note on the selected transaction — /note [text]", ["nota en la transacción — /note [texto]", "note sur la transaction — /note [texte]", "Notiz zur Transaktion — /note [Text]", "nota na transação — /note [texto]", "заметка к транзакции — /note [текст]", "所选交易备注 — /note [文本]", "取引にメモ — /note [テキスト]"]),
    ("name the address on screen — /name [text] (bare clears)", ["nombrar la dirección — /name [texto] (vacío borra)", "nommer l'adresse — /name [texte] (vide efface)", "Adresse benennen — /name [Text] (leer löscht)", "nomear o endereço — /name [texto] (vazio limpa)", "назвать адрес — /name [текст] (пусто сбросит)", "命名当前地址 — /name [文本]（留空清除）", "表示中のアドレスを命名 — /name [テキスト]（空で解除）"]),
    ("filter activity — /find [text] (bare clears)", ["filtrar actividad — /find [texto] (vacío borra)", "filtrer l'activité — /find [texte] (vide efface)", "Aktivität filtern — /find [Text] (leer löscht)", "filtrar atividade — /find [texto] (vazio limpa)", "фильтр операций — /find [текст] (пусто сбросит)", "筛选活动 — /find [文本]（留空清除）", "履歴を絞り込み — /find [テキスト]（空で解除）"]),
    ("activity as CSV — /export [path]", ["actividad en CSV — /export [ruta]", "activité en CSV — /export [chemin]", "Aktivität als CSV — /export [Pfad]", "atividade em CSV — /export [caminho]", "операции в CSV — /export [путь]", "导出 CSV — /export [路径]", "履歴を CSV 出力 — /export [パス]"]),
    ("copy the address on screen (OSC52)", ["copiar la dirección en pantalla (OSC52)", "copier l'adresse affichée (OSC52)", "Adresse am Bildschirm kopieren (OSC52)", "copiar o endereço na tela (OSC52)", "копировать адрес на экране (OSC52)", "复制当前地址（OSC52）", "表示中のアドレスをコピー（OSC52）"]),
    ("save wallet now", ["guardar la cartera ahora", "enregistrer maintenant", "Wallet jetzt speichern", "salvar a carteira agora", "сохранить кошелёк", "立即保存钱包", "今すぐ保存"]),
    ("address book — /contact [add <name> <address> | rm <name>]", ["agenda — /contact [add <nombre> <dirección> | rm <nombre>]", "carnet d'adresses — /contact [add <nom> <adresse> | rm <nom>]", "Adressbuch — /contact [add <Name> <Adresse> | rm <Name>]", "agenda — /contact [add <nome> <endereço> | rm <nome>]", "адресная книга — /contact [add <имя> <адрес> | rm <имя>]", "地址簿 — /contact [add <名称> <地址> | rm <名称>]", "アドレス帳 — /contact [add <名前> <アドレス> | rm <名前>]"]),
    // Remaining swap footer hints.
    ("tab field  enter quote/create  r re-quote  g rail  ·  ^n new address", ["tab campo  enter cotizar/crear  r recotizar  g ruta  ·  ^n nueva dirección", "tab champ  entrée devis/créer  r re-devis  g rail  ·  ^n nouvelle adresse", "tab Feld  enter Angebot/erstellen  r neu quoten  g Rail  ·  ^n neue Adresse", "tab campo  enter cotar/criar  r recotar  g rota  ·  ^n novo endereço", "tab поле  enter котировка/создать  r пересчёт  g путь  ·  ^n новый адрес", "tab 字段  enter 报价/创建  r 重新报价  g 通道  ·  ^n 新地址", "tab 項目  enter 見積/作成  r 再見積  g 経路  ·  ^n 新規アドレス"]),
    ("tab field  enter pick/quote  ↑↓ chain  ·  ^n new address", ["tab campo  enter elegir/cotizar  ↑↓ cadena  ·  ^n nueva dirección", "tab champ  entrée choisir/devis  ↑↓ chaîne  ·  ^n nouvelle adresse", "tab Feld  enter wählen/Angebot  ↑↓ Chain  ·  ^n neue Adresse", "tab campo  enter escolher/cotar  ↑↓ rede  ·  ^n novo endereço", "tab поле  enter выбор/котировка  ↑↓ сеть  ·  ^n новый адрес", "tab 字段  enter 选择/报价  ↑↓ 链  ·  ^n 新地址", "tab 項目  enter 選択/見積  ↑↓ チェーン  ·  ^n 新規アドレス"]),
];

/// `format!` for a translated template. Only positional `{}` holes are
/// filled, in order — the templates in [`STRINGS`] use no other form.
#[macro_export]
macro_rules! trf {
    ($key:expr $(, $arg:expr)* $(,)?) => {{
        let mut out = $crate::i18n::tr($key).to_string();
        $(
            let value = ::std::format!("{}", $arg);
            if let Some(pos) = out.find("{}") {
                out.replace_range(pos..pos + 2, &value);
            }
        )*
        out
    }};
}

/// Translate an English UI string into the active language.
///
/// English text is the key: a string with no row falls back to the
/// English original, so a missed label never renders empty.
pub fn tr(text: &'static str) -> &'static str {
    tr_for(current(), text)
}

/// Translate a stored string (a status message, say) by its value.
///
/// Unlike [`tr`] the text need not be a literal, so it works for the
/// messages that arrive from a worker thread. Error text with no row
/// falls back to itself unchanged.
pub fn tr_str(text: &str) -> &str {
    if current() == Lang::En {
        return text;
    }
    let i = current() as usize - 1;
    STRINGS
        .iter()
        .find(|(en, _)| *en == text)
        .map(|(_, t)| t[i])
        .unwrap_or(text)
}

fn tr_for(lang: Lang, text: &'static str) -> &'static str {
    if lang == Lang::En {
        return text;
    }
    let i = lang as usize - 1;
    STRINGS
        .iter()
        .find(|(en, _)| *en == text)
        .map(|(_, t)| t[i])
        .unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_languages_parse_and_have_translations() {
        let keys = [
            "tab.wallet",
            "tab.send",
            "tab.receive",
            "tab.swap",
            "tab.outputs",
            "tab.node",
            "tab.local",
            "tab.miner",
            "card.wallet",
            "card.address",
            "card.activity",
            "card.send",
            "card.receive",
            "card.swap",
            "card.outputs",
            "card.node",
            "card.miner",
            "card.language",
            "card.themes",
            "card.fee",
            "card.network",
            "hero.available",
            "hero.unlocked",
            "status.up_to_date",
            "status.syncing",
            "status.connecting",
            "status.offline",
            "status.no_daemon",
            "field.sell",
            "field.buy",
            "field.sell_amount",
            "field.receive_to",
            "field.mode",
            "field.threads",
            "field.workers",
            "field.dev_fee",
            "field.height",
            "field.difficulty",
            "field.reward",
        ];
        for &lang in ALL {
            assert_eq!(Lang::parse(lang.code()), Some(lang));
            assert_eq!(Lang::parse(lang.name()), Some(lang));
            for k in keys {
                assert!(!t_for(lang, k).is_empty(), "missing {k} for {:?}", lang);
            }
            for (en, _) in STRINGS {
                assert!(
                    !tr_for(lang, en).is_empty(),
                    "missing translation for {en:?} in {lang:?}"
                );
            }
        }
    }

    #[test]
    fn english_text_switches_language_and_unknown_text_falls_back() {
        assert_eq!(tr_for(Lang::Es, "synced"), "sincronizado");
        assert_eq!(tr_for(Lang::Ja, "no address yet"), "アドレス未作成");
        assert_eq!(tr_for(Lang::En, "synced"), "synced");
        assert_eq!(tr_for(Lang::Fr, "not in the table"), "not in the table");
    }

    #[test]
    fn every_row_fills_every_language() {
        for (en, row) in STRINGS {
            for (i, cell) in row.iter().enumerate() {
                assert!(!cell.is_empty(), "{en:?} missing language #{i}");
            }
        }
    }
}
