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

/// Look up a UI string in the currently active language.
pub fn t(key: &str) -> &'static str {
    match (current(), key) {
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
            set(lang);
            for k in keys {
                assert!(!t(k).is_empty(), "missing {k} for {:?}", lang);
            }
        }
        set(Lang::En);
    }
}
