//! Every text shown to the user, in Italian, in one place.
//! No logic besides small formatting helpers.

use crate::model::{FolderIcon, ModelError, Protocol};
use crate::secrets::SecretsError;
use crate::session::SessionError;
use crate::session::ssh_command::BadValue;

/// Where the passwords are, after «in»: the credential store of this system.
#[cfg(windows)]
macro_rules! in_store {
    () => {
        "nell'archivio credenziali di Windows"
    };
}
#[cfg(not(windows))]
macro_rules! in_store {
    () => {
        "nel Portachiavi del Mac"
    };
}

/// The credential store of this system, at the start of a sentence.
#[cfg(windows)]
macro_rules! the_store {
    () => {
        "L'archivio credenziali di Windows"
    };
}
#[cfg(not(windows))]
macro_rules! the_store {
    () => {
        "Il Portachiavi"
    };
}

pub const DASHBOARD: &str = "Dashboard";
pub const SEARCH_HINT: &str = "Cerca… (Ctrl+K)";
pub const NEW_HOST: &str = "+ Nuova connessione";
pub const NEW_FOLDER: &str = "+";
pub const NEW_FOLDER_HINT: &str = "Nuova cartella";
pub const ALL: &str = "Tutte";
pub const FAVORITES: &str = "Preferiti";
pub const FOLDERS: &str = "Cartelle";

pub const CONNECT: &str = "Connetti";
pub const EDIT: &str = "Modifica";
pub const DUPLICATE: &str = "Duplica";
pub const MOVE_TO: &str = "Sposta in";
pub const DELETE: &str = "Elimina";
pub const RENAME: &str = "Rinomina";
pub const NEW_SUBFOLDER: &str = "Nuova sottocartella";
pub const ADD_FAVORITE: &str = "Aggiungi ai preferiti";
pub const REMOVE_FAVORITE: &str = "Togli dai preferiti";
pub const NO_FOLDER: &str = "(nessuna cartella)";

pub const SAVE: &str = "Salva";
pub const CANCEL: &str = "Annulla";
pub const CLOSE: &str = "Chiudi";

pub const HOST_NEW_TITLE: &str = "Nuova connessione";
pub const HOST_EDIT_TITLE: &str = "Modifica connessione";
pub const FOLDER_NEW_TITLE: &str = "Nuova cartella";
pub const FOLDER_EDIT_TITLE: &str = "Modifica cartella";
pub const FIELD_NAME: &str = "Nome";
pub const FIELD_ADDRESS: &str = "Indirizzo";
pub const FIELD_PROTOCOL: &str = "Protocollo";
pub const FIELD_FOLDER: &str = "Cartella";
pub const ADVANCED: &str = "Avanzate";
pub const FIELD_PORT: &str = "Porta";
pub const FIELD_CREDENTIAL: &str = "Profilo credenziali";
pub const FIELD_ICON: &str = "Icona";
pub const NO_ICON: &str = "Nessuna";
pub const ICON_MONO: &str = "Bianco e nero";
pub const ICON_COLOR: &str = "A colori";
pub const FIELD_NOTES: &str = "Note";
pub const FIELD_FAVORITE: &str = "Tra i preferiti";
pub const ADDRESS_HINT: &str = "nome o indirizzo IP";
pub const WEB_ADDRESS_HINT: &str = "nome, IP o indirizzo completo (https://…)";

pub const PROFILES: &str = "Credenziali";
pub const PROFILES_INTRO: &str = concat!(
    "Utente e password riusabili. Stanno ",
    in_store!(),
    ", mai su file."
);
pub const NO_PROFILES: &str = "Nessun profilo.";
pub const NEW_PROFILE: &str = "+ Profilo";
pub const PROFILE_NEW_TITLE: &str = "Nuovo profilo";
pub const PROFILE_EDIT_TITLE: &str = "Modifica profilo";
pub const FIELD_USER: &str = "Utente";
pub const USER_HINT: &str = "utente oppure DOMINIO\\utente";
pub const FIELD_PASSWORD: &str = "Password";
pub const PASSWORD_KEEP_HINT: &str = "vuota = resta quella salvata";
pub const PROFILE_REFRESH_TITLE: &str = "Aggiorna profilo";
pub const PROFILE_REFRESH_PASSWORD: &str =
    "Scrivi la nuova password: quella del profilo non funziona più.";

/// Windows saved new credentials for `host` and does not let HostCon read the password.
pub fn profile_refresh_intro(host: &str) -> String {
    format!(
        "Per «{host}» hai inserito nuove credenziali nella finestra di Windows e le hai memorizzate. Windows non fa leggere la password a HostCon: scrivila di nuovo qui per aggiornare il profilo. Vale per tutte le connessioni che lo usano."
    )
}

pub fn profile_refreshed(profile: &str, host: &str) -> String {
    format!(
        "Profilo «{profile}» aggiornato: da ora «{host}» usa queste credenziali e non più quelle memorizzate da Windows."
    )
}
pub const INHERIT_CREDENTIAL: &str = "(dalla cartella)";
pub const NO_CREDENTIAL: &str = "(nessuno)";

pub const IMPORT: &str = "Importa…";
pub const IMPORT_CONFIRM: &str = "Importa";
pub const IMPORT_READING: &str = "Lettura del file…";
/// Folder that receives a HostCon export added to connections already here.
pub const RESTORE_FOLDER: &str = "HostCon importato";
/// Folder that receives an mRemoteNG import.
pub const IMPORT_FOLDER: &str = "mRemoteNG";
pub const IMPORT_NO_NAME: &str = "Senza nome";
pub const IMPORT_DETAILS: &str = "Dettagli";
pub const IMPORT_PICK_TITLE: &str = "Importa connessioni";
pub const IMPORT_FILTER: &str = "HostCon, mRemoteNG o Desktop remoto (*.hostcon; *.xml; *.rdp)";
pub const IMPORT_PROTECTED: &str = "Il file è protetto da una password personalizzata: le \
     password non si possono leggere. Le connessioni si importano senza.";

pub fn import_title(mremoteng: bool) -> &'static str {
    if mremoteng {
        "Importa da mRemoteNG"
    } else {
        "Importa file .rdp"
    }
}

/// "Connessioni: 3 (2 RDP, 1 SSH)": RDP and SSH always, the other protocols when present.
pub fn import_hosts(counts: &[(Protocol, usize)]) -> String {
    let total: usize = counts.iter().map(|(_, n)| n).sum();
    let parts: Vec<String> = counts
        .iter()
        .filter(|(p, n)| *n > 0 || matches!(p, Protocol::Rdp | Protocol::Ssh))
        .map(|(p, n)| format!("{n} {}", protocol(*p)))
        .collect();
    format!("Connessioni: {total} ({})", parts.join(", "))
}

pub fn import_folders(folders: usize, into: Option<&str>) -> String {
    match into {
        Some(into) => format!("Cartelle: {folders}, dentro una nuova cartella «{into}»"),
        None => "Le connessioni vanno in cima, fuori dalle cartelle.".to_owned(),
    }
}

pub fn import_profiles(profiles: usize) -> String {
    format!(
        concat!(
            "Profili di credenziali: {} (utente e password, ",
            in_store!(),
            "; uno già uguale si riusa)"
        ),
        profiles
    )
}

pub fn import_users_without_password(count: usize) -> String {
    if count == 1 {
        return "1 connessione RDP ha un utente ma nessuna password leggibile: dopo \
                l'importazione assegnale un profilo."
            .to_owned();
    }
    format!(
        "{count} connessioni RDP hanno un utente ma nessuna password leggibile: dopo \
         l'importazione assegna loro un profilo."
    )
}

pub fn import_skipped(count: usize) -> String {
    format!("Non importate: {count} (protocollo che HostCon non apre, o senza indirizzo)")
}

pub fn import_skip_reason(reason: &crate::import::SkipReason) -> String {
    match reason {
        crate::import::SkipReason::Protocol(name) => format!("protocollo {name}"),
        crate::import::SkipReason::NoAddress => "senza indirizzo".to_owned(),
    }
}

pub fn import_done(summary: &crate::import::Summary) -> String {
    let place = summary
        .folder
        .as_deref()
        .map(|f| format!(" nella cartella «{f}»"))
        .unwrap_or_default();
    format!(
        "Importate {} connessioni{place}; profili creati: {}.",
        summary.hosts, summary.profiles
    )
}

pub const EXPORT: &str = "Esporta…";
pub const EXPORT_CONFIRM: &str = "Esporta";
pub const EXPORT_TITLE: &str = "Esporta connessioni";
pub const EXPORT_HINT: &str =
    "Tutto o una parte, password comprese, in un file cifrato per un altro PC.";
pub const EXPORT_NOTHING: &str = "Scegli almeno una cartella o una connessione da esportare.";
pub const EXPORT_PART_NOTE: &str =
    "Se non esporti tutto, dei profili vanno solo quelli usati da ciò che scegli.";

/// Header of the section that chooses what goes in an export.
pub fn export_what(chosen: usize, total: usize, all: bool) -> String {
    if all {
        "Cosa esportare: tutto".to_owned()
    } else {
        format!("Cosa esportare: {chosen} connessioni su {total}")
    }
}
pub const EXPORT_EXPLAIN: &str = "Il file contiene anche le password dei profili. È cifrato \
     con la password che scegli qui: servirà per importarlo, e senza di essa non si può aprire \
     né recuperare.";
pub const EXPORT_PASSWORD_AGAIN: &str = "Ripeti";
pub const EXPORT_PICK_TITLE: &str = "Esporta HostCon";
pub const EXPORT_FILTER: &str = "Esportazione HostCon (*.hostcon)";
/// Suggested name of the export file, without the extension.
pub const EXPORT_FILE_NAME: &str = "HostCon";
pub const EXPORT_WORKING: &str = "Esportazione in corso…";

pub fn export_password_problem(problem: crate::export::PasswordProblem) -> String {
    use crate::export::PasswordProblem;
    match problem {
        PasswordProblem::TooShort => format!(
            "La password deve avere almeno {} caratteri.",
            crate::export::MIN_PASSWORD
        ),
        PasswordProblem::Different => "Le due password non coincidono.".to_owned(),
    }
}

pub fn export_done(path: &std::path::Path, hosts: usize, profiles: usize) -> String {
    format!(
        "Esportate {hosts} connessioni e {profiles} profili in {}.",
        path.display()
    )
}

pub fn export_failed(why: &str) -> String {
    format!("Esportazione non riuscita: {why}")
}

pub fn export_error(error: &crate::export::ExportError) -> String {
    use crate::export::ExportError;
    match error {
        ExportError::NotExport => "non è un file esportato da HostCon.".to_owned(),
        ExportError::Newer => {
            "il file viene da una versione più recente di HostCon: aggiorna questa.".to_owned()
        }
        ExportError::WrongPassword => "password sbagliata, o file danneggiato.".to_owned(),
        ExportError::Invalid => "il contenuto del file non è valido.".to_owned(),
        ExportError::Random => "il sistema non ha fornito numeri casuali.".to_owned(),
        ExportError::Secrets(error) => secrets_error(error),
    }
}

/// Why an export did not open, as a sentence of its own under the password field.
pub fn unlock_error(error: &crate::export::ExportError) -> String {
    let why = export_error(error);
    let mut chars = why.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => why,
    }
}
pub const UNLOCK_TITLE: &str = "Importa da HostCon";
pub fn unlock_explain(file: &str) -> String {
    format!("{file} è cifrato: scrivi la password scelta quando è stato esportato.")
}
pub const UNLOCK_CONFIRM: &str = "Apri";
pub const UNLOCK_WORKING: &str = "Apertura del file…";

pub fn restore_folders(folders: usize) -> String {
    format!("Cartelle: {folders}")
}
pub fn restore_profiles(profiles: usize) -> String {
    format!("Profili credenziali, con le password: {profiles}")
}
pub const RESTORE_INTO_EMPTY: &str = "Tutto torna com'era, impostazioni comprese.";
pub fn restore_into_folder(folder: &str) -> String {
    format!(
        "Ci sono già connessioni: le nuove andranno nella cartella «{folder}» e le impostazioni \
         restano queste. I profili con lo stesso nome non vengono sovrascritti."
    )
}

pub fn restore_done(restored: &crate::export::Restored) -> String {
    let place = restored
        .folder
        .as_deref()
        .map(|f| format!(" nella cartella «{f}»"))
        .unwrap_or_default();
    format!(
        "Importate {} connessioni{place}; profili creati: {}.",
        restored.hosts, restored.profiles
    )
}

pub fn import_failed(error: &crate::import::ImportError) -> String {
    use crate::import::ImportError;
    let why = match error {
        ImportError::Read { file, error } => format!("impossibile leggere {file} ({error})."),
        ImportError::NotMRemoteNg { file, .. } => {
            format!("{file} non è un file di connessioni di mRemoteNG.")
        }
        ImportError::Encrypted { file } => format!(
            "{file} è cifrato per intero con una password personalizzata: in mRemoteNG togli \
             la cifratura completa del file, poi riprova."
        ),
        ImportError::NotRdp { file } => format!("{file} non contiene un indirizzo."),
        ImportError::NotHostCon { file } => format!("{file} non è un file esportato da HostCon."),
        ImportError::UnknownKind { file } => {
            format!(
                "{file}: si importano solo confCons.xml di mRemoteNG, file .rdp e file .hostcon (uno alla volta)."
            )
        }
        ImportError::Empty => "nel file non c'è niente da importare.".to_owned(),
        ImportError::Thread(error) => format!("impossibile avviare la lettura ({error})."),
    };
    format!("Importazione non riuscita: {why}")
}

pub fn import_apply_failed(error: &crate::import::ApplyError) -> String {
    use crate::import::ApplyError;
    let why = match error {
        ApplyError::Secrets(error) => secrets_error(error),
        ApplyError::Model(error) => model_error(error),
    };
    format!("Importazione interrotta: {why}")
}

pub const EMPTY_CATALOG: &str =
    "Nessuna connessione salvata.\nAggiungine una con «+ Nuova connessione».";
pub const EMPTY_SEARCH: &str = "Nessuna connessione corrisponde alla ricerca.";
pub const EMPTY_GROUP: &str = "Nessuna connessione qui.";
pub const INVALID_PORT: &str = "La porta deve essere un numero tra 1 e 65535.";
pub const CONNECTING: &str = "Connessione in corso…";
pub const OPEN_EXTERNAL: &str = "Apri in finestra esterna";
pub const FULL_SCREEN: &str = "Schermo intero";
pub const RECONNECT: &str = "Riconnetti";

/// How the program of a terminal tab ended; its own messages stay on the screen above.
pub fn terminal_ended(host: &str, code: Option<i32>) -> String {
    match code {
        Some(code) => format!("{host}: la sessione si è chiusa (codice {code})."),
        None => format!("{host}: la sessione si è chiusa."),
    }
}

/// Why a session in a tab ended, under its name.
pub fn session_ended(host: &str, reason: &str) -> String {
    format!("{host}: la sessione si è chiusa.\n{reason}")
}

pub fn control_error(code: i32) -> String {
    format!("Errore interno del controllo Desktop remoto (codice {code}).")
}

/// The tab could not host the session, so it opened in `mstsc`.
pub fn embedded_unavailable(host: &str, error: &SessionError) -> String {
    format!(
        "{} Aperta in finestra esterna.",
        session_failed(host, error)
    )
}

pub fn protocol(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::Rdp => "RDP",
        Protocol::Ssh => "SSH",
        Protocol::Web => "Web",
        Protocol::Telnet => "Telnet",
        Protocol::Vnc => "VNC",
    }
}

/// What a folder icon stands for: its tooltip in the folder dialog.
pub fn folder_icon(icon: FolderIcon) -> &'static str {
    match icon {
        FolderIcon::Windows => "Windows",
        FolderIcon::Linux => "Linux",
        FolderIcon::Ssh => "SSH",
        FolderIcon::Server => "Server",
        FolderIcon::Network => "Rete",
        FolderIcon::Web => "Web",
        FolderIcon::Cloud => "Cloud",
        FolderIcon::Database => "Database",
        FolderIcon::Security => "Sicurezza",
        FolderIcon::Office => "Ufficio / cliente",
        FolderIcon::Home => "Casa",
        FolderIcon::Star => "Importante",
    }
}

pub fn default_port_hint(port: u16) -> String {
    format!("{port} (di serie)")
}

pub fn copy_of(name: &str) -> String {
    format!("{name} (copia)")
}

pub fn confirm_delete_host(name: &str) -> String {
    format!("Eliminare la connessione «{name}»?")
}

pub fn confirm_delete_folder(name: &str, folders: usize, hosts: usize) -> String {
    let inside = match (folders, hosts) {
        (0, 0) => "È vuota.".to_owned(),
        (f, h) => format!("Contiene {f} sottocartelle e {h} connessioni: verranno eliminate."),
    };
    format!("Eliminare la cartella «{name}»?\n{inside}")
}

pub fn load_failed(reason: &str) -> String {
    format!(
        "Impossibile leggere le connessioni salvate: {reason}\nIl file non è stato toccato; finché non si risolve, le modifiche non vengono salvate."
    )
}

pub fn save_failed(reason: &str) -> String {
    format!("Impossibile salvare le connessioni: {reason}")
}

pub const SETTINGS: &str = "Impostazioni";
pub const SETTING_REACHABILITY: &str = "Controlla se gli host rispondono";
pub const SETTING_REACHABILITY_HINT: &str = "Ogni minuto, mentre si vede la Dashboard, prova ad \
     aprire la porta di ogni host (senza accedere) e mette un pallino sul riquadro: pieno se \
     risponde, vuoto se no. Spento, non parte nessun controllo.";
pub const SETTING_PREVIEWS: &str = "Mostra l'anteprima delle sessioni";
pub const SETTING_PREVIEWS_HINT: &str = "Qualche secondo dopo l'accesso, e quando si lascia la \
     scheda, salva una piccola immagine del desktop remoto RDP e la mostra sul riquadro. Restano \
     solo su questo PC. Spento, non ne scatta più e cancella quelle salvate.";
pub const SETTING_THEME: &str = "Tema";
pub const SETTING_ACCENT: &str = "Accento";
pub const SETTING_START_VIEW: &str = "All'avvio mostra";
pub const SETTING_VNC_VIEWER: &str = "Visualizzatore VNC";
#[cfg(windows)]
pub const SETTING_VNC_VIEWER_HINT: &str = "vuoto = cerca TightVNC, TigerVNC, RealVNC o UltraVNC";
#[cfg(not(windows))]
pub const SETTING_VNC_VIEWER_HINT: &str = "vuoto = Condivisione schermo di macOS";
pub const CHECK_UPDATES: &str = "Cerca aggiornamenti";
pub const CHECK_UPDATES_HINT: &str = "Chiede a GitHub qual è l'ultima versione di HostCon. \
     Lo fa solo quando premi qui: HostCon non controlla mai da solo.";
pub const UPDATE_CHECKING: &str = "Controllo in corso…";
pub const UPDATE_NONE: &str = "HostCon è aggiornato.";
pub fn update_available(version: &str) -> String {
    format!("C'è HostCon {version}.")
}
pub const UPDATE_INSTALL: &str = "Aggiorna e riavvia";
pub const UPDATE_INSTALL_HINT: &str = "Scarica la nuova versione e ne controlla l'integrità, poi \
     chiude HostCon, la installa e riapre HostCon. Connessioni, impostazioni e profili di \
     credenziali restano.";
pub const UPDATE_SESSIONS_CLOSE: &str = "Le sessioni aperte si chiuderanno.";
pub const UPDATE_DOWNLOAD: &str = "Scarica";
pub const UPDATE_DOWNLOAD_HINT: &str = "Questa copia di HostCon non è installata (è quella \
     portabile): apre la pagina della nuova versione, da cui scaricarla.";
pub const UPDATE_NEWS: &str = "Novità";
pub const UPDATE_DOWNLOADING: &str = "Scaricamento in corso…";
pub fn update_failed(error: &crate::update::UpdateError) -> String {
    use crate::update::UpdateError;
    let why = match error {
        UpdateError::Curl(e) => format!("curl non si avvia ({e})."),
        UpdateError::Download(said) => format!("GitHub non risponde come previsto ({said})."),
        UpdateError::NoSums | UpdateError::NoFile => {
            "l'ultimo rilascio non ha il file per questo sistema.".to_owned()
        }
        UpdateError::Checksum => {
            "il file scaricato non corrisponde al suo SHA-256 ed è stato cancellato.".to_owned()
        }
        UpdateError::Disk(e) => format!("impossibile scrivere il file ({e})."),
        UpdateError::Install(e) => format!("l'installazione non parte ({e})."),
        UpdateError::Thread(e) => format!("impossibile cominciare ({e})."),
    };
    format!("Aggiornamento non riuscito: {why}")
}

pub const SHORTCUTS: &str = "Scorciatoie da tastiera";
/// Key and what it does; in a session window (RDP) the keys go to the remote PC.
pub const SHORTCUT_LIST: [(&str, &str); 7] = [
    ("Ctrl+K", "cerca"),
    ("Invio", "nella ricerca, connette al primo risultato"),
    ("Ctrl+N", "nuova connessione"),
    ("Ctrl+Tab", "scheda successiva (con Maiusc: precedente)"),
    ("Ctrl+F4", "chiude la scheda"),
    ("Ctrl+,", "impostazioni"),
    (
        "Ctrl + / Ctrl −",
        "ingrandisce o riduce l'interfaccia (Ctrl+0: normale)",
    ),
];
pub const SHORTCUTS_NOTE: &str = "Connessione al volo: nella ricerca «rdp indirizzo», \
     «ssh utente@host», «telnet host» o «vnc host», poi Invio; non si salva nulla.\nCon un terminale davanti Ctrl+K, Ctrl+N, \
     Ctrl+, e Ctrl +/− vanno al programma. HostCon si chiude solo con la X della finestra. In una sessione RDP tutti i tasti vanno al PC remoto: per \
     tornare qui si usa il mouse.";

pub fn theme(theme: crate::settings::Theme) -> &'static str {
    match theme {
        crate::settings::Theme::System => "Come Windows",
        crate::settings::Theme::Dark => "Scuro",
        crate::settings::Theme::Light => "Chiaro",
    }
}

pub fn accent(accent: crate::settings::Accent) -> &'static str {
    use crate::settings::Accent;
    match accent {
        Accent::Blue => "Blu",
        Accent::Green => "Verde",
        Accent::Purple => "Viola",
        Accent::Orange => "Arancio",
        Accent::Red => "Rosso",
        Accent::Pink => "Rosa",
        Accent::Gray => "Grigio",
    }
}

pub fn settings_load_failed(reason: &str) -> String {
    format!("Impossibile leggere le impostazioni ({reason}): valgono quelle di serie.")
}

pub fn settings_save_failed(reason: &str) -> String {
    format!("Impossibile salvare le impostazioni: {reason}")
}

pub fn reach(reach: crate::reachability::Reach, port: u16) -> String {
    match reach {
        crate::reachability::Reach::Up => format!("Risponde sulla porta {port}"),
        crate::reachability::Reach::Down => format!("Non risponde sulla porta {port}"),
    }
}

/// The button that opens a connection typed in the search box.
pub fn quick_connect(name: &str) -> String {
    format!("Connetti a «{name}» senza salvarla (Invio)")
}

pub fn model_error(error: &ModelError) -> String {
    match error {
        ModelError::EmptyName => "Il nome è obbligatorio.".to_owned(),
        ModelError::EmptyAddress => "L'indirizzo è obbligatorio.".to_owned(),
        ModelError::FolderCycle => {
            "Una cartella non può stare dentro sé stessa o una sua sottocartella.".to_owned()
        }
        ModelError::UnknownFolder(_) => "La cartella non esiste più.".to_owned(),
        ModelError::UnknownHost(_) => "La connessione non esiste più.".to_owned(),
        ModelError::DuplicateId(_) => "L'elenco delle connessioni è incoerente.".to_owned(),
        ModelError::BadWebAddress => {
            "Indirizzo web non valido: per esempio https://nas.lab.test:5001/admin.".to_owned()
        }
    }
}

/// A profile named by a host or folder but absent from the credential store of this PC.
pub fn missing_profile(name: &str) -> String {
    format!("{name} (non trovato)")
}

pub fn confirm_delete_profile(name: &str, folders: usize, hosts: usize) -> String {
    let used = match (folders, hosts) {
        (0, 0) => "Nessuna connessione lo usa.".to_owned(),
        (f, h) => format!("Lo usano {h} connessioni e {f} cartelle: resteranno senza profilo."),
    };
    format!("Eliminare il profilo «{name}»?\n{used}")
}

pub fn profiles_failed(reason: &str) -> String {
    format!("Impossibile leggere i profili di credenziali: {reason}")
}

pub fn secrets_error(error: &SecretsError) -> String {
    match error {
        SecretsError::EmptyName => "Il nome è obbligatorio.".to_owned(),
        SecretsError::EmptyUser => "L'utente è obbligatorio.".to_owned(),
        SecretsError::EmptyPassword => "La password è obbligatoria.".to_owned(),
        SecretsError::PasswordTooLong => "La password è troppo lunga.".to_owned(),
        SecretsError::Duplicate => "Esiste già un profilo con questo nome.".to_owned(),
        SecretsError::NotFound => "Il profilo non esiste più.".to_owned(),
        SecretsError::Store(code) => {
            format!(
                concat!(the_store!(), " ha risposto con l'errore {:#010x}."),
                code
            )
        }
    }
}

pub const RDP_WINDOWED: &str = "In una finestra (non a schermo intero)";
pub const RDP_ALL_SCREENS: &str = "Su tutti gli schermi";
pub const RDP_CLIPBOARD: &str = "Appunti condivisi";
pub const RDP_REPLACE_SAVED: &str = "Usa sempre il profilo";
pub const RDP_REPLACE_SAVED_HINT: &str = "Se Windows ha già una password salvata per questo host (per esempio con «Ricorda credenziali»), HostCon la toglie da Gestione credenziali e usa quella del profilo. La password tolta non si recupera.";
pub const FIELD_GATEWAY: &str = "Gateway";
pub const SSH_QUESTION_TITLE: &str = "HostCon — SSH";
pub const FIELD_SSH_USER: &str = "Utente SSH";
pub const SSH_USER_HINT: &str = "dal profilo, o da OpenSSH";
pub const FIELD_SSH_KEY: &str = "Chiave privata";
pub const SSH_KEY_HINT: &str = "percorso del file; vuoto = OpenSSH sceglie";
pub const GATEWAY_HINT: &str = "nessuno";
pub const WEB_HTTP: &str = "HTTP non cifrato (non HTTPS)";
pub const FIELD_WEB_PATH: &str = "Percorso";
pub const WEB_PATH_HINT: &str = "per esempio /admin; vuoto = pagina iniziale";

pub fn profile_not_here(name: &str) -> String {
    format!("Il profilo «{name}» non è in questo PC: Desktop remoto chiederà utente e password.")
}

pub fn credentials_already_saved(host: &str) -> String {
    format!(
        "{host}: Windows ha già credenziali salvate per questo host e Desktop remoto usa quelle, non il profilo. Per usare il profilo, attiva «{RDP_REPLACE_SAVED}» in «{ADVANCED}» della connessione."
    )
}

pub fn session_failed(host: &str, error: &SessionError) -> String {
    let reason = match error {
        SessionError::Credential(error) => secrets_error(error),
        SessionError::File(error) => format!("impossibile scrivere il file temporaneo ({error})."),
        SessionError::Start(error) => format!("impossibile avviare Desktop remoto ({error})."),
        SessionError::SshMissing => SSH_MISSING.to_owned(),
        SessionError::TelnetMissing => TELNET_MISSING.to_owned(),
        SessionError::VncViewerMissing => format!(
            "nessun visualizzatore VNC trovato. Installane uno (per esempio TightVNC o TigerVNC) oppure indica il programma in «{SETTINGS}» › «{SETTING_VNC_VIEWER}»."
        ),
        SessionError::VncStart(error) => {
            format!(
                "impossibile avviare il visualizzatore VNC ({error}). Controlla il programma in «{SETTINGS}»."
            )
        }
        SessionError::BadValue(BadValue::Address) => {
            "l'indirizzo non può cominciare con «-» né contenere spazi.".to_owned()
        }
        SessionError::BadValue(BadValue::User) => {
            "l'utente contiene caratteri non validi.".to_owned()
        }
        SessionError::BadValue(BadValue::Key) => {
            "il percorso della chiave contiene caratteri non validi.".to_owned()
        }
        SessionError::StartTerminal(error) => {
            format!("impossibile aprire il terminale ({error}).")
        }
        SessionError::NoWindow => "la finestra di HostCon non può ospitare la sessione.".to_owned(),
        SessionError::Embed(error) => {
            format!("il controllo Desktop remoto non si è avviato ({error}).")
        }
        SessionError::Browser(error) => format!("impossibile aprire il browser ({error})."),
        SessionError::NotHere => "su macOS non è ancora disponibile.".to_owned(),
        SessionError::RdpClientMissing => "Windows App di Microsoft non è installata. Si scarica gratis dal Mac App Store; poi il doppio clic apre la connessione lì.".to_owned(),
    };
    format!("{host}: {reason}")
}

pub fn profile_not_here_ssh(name: &str) -> String {
    format!("Il profilo «{name}» non è in questo PC: la password la chiede SSH nel terminale.")
}

pub const NOT_NOW: &str = "Non ora";
pub const QUICK_PROFILE_INTRO: &str = concat!(
    "Salvate ",
    in_store!(),
    " come profilo di questa connessione. Si possono cambiare da «Credenziali»."
);

pub fn quick_profile_title(host: &str) -> String {
    format!("Credenziali per «{host}»")
}

#[cfg(windows)]
const SSH_MISSING: &str = "il client SSH di Windows non è installato. Si aggiunge da Impostazioni › Sistema › Funzionalità facoltative › «Client OpenSSH».";
#[cfg(not(windows))]
const SSH_MISSING: &str = "il client SSH di macOS (/usr/bin/ssh) non c'è.";
#[cfg(windows)]
const TELNET_MISSING: &str = "il client Telnet di Windows non è installato. Si attiva da Pannello di controllo › Programmi › «Attiva o disattiva funzionalità di Windows» › «Client Telnet».";
#[cfg(not(windows))]
const TELNET_MISSING: &str =
    "macOS non ha un client Telnet. Se ne installa uno con Homebrew (brew install telnet).";
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_import_count_names_rdp_and_ssh_and_the_others_present() {
        let counts = [
            (Protocol::Rdp, 2),
            (Protocol::Ssh, 0),
            (Protocol::Telnet, 0),
            (Protocol::Vnc, 1),
            (Protocol::Web, 0),
        ];
        assert_eq!(
            import_hosts(&counts),
            "Connessioni: 3 (2 RDP, 0 SSH, 1 VNC)"
        );
    }
}
