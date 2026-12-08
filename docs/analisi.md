# HostCon — analisi iniziale

Data: 2026-12-07. Stato: approvata come base di partenza; le voci **[DA VERIFICARE]** vanno confermate con una prova (spike) prima di costruirci sopra.

## 1. Obiettivo

Un'app Windows che raccoglie in un posto solo le connessioni a tanti host remoti e le apre con un doppio clic. Prima di tutto **RDP verso Windows** e **SSH**; poi VNC, Telnet, pagine web di amministrazione, strumenti esterni.

Il modello è mRemoteNG, ma con tre differenze volute:

1. **Interfaccia minimale.** Un elenco a sinistra, le sessioni a schede a destra, una ricerca rapida. Niente griglia con decine di proprietà sempre in vista.
2. **Leggera e immediata.** Un solo `.exe`, nessun runtime da installare, avvio istantaneo, poca memoria a riposo.
3. **Password al sicuro di serie.** Mai in chiaro nel file delle connessioni: stanno nell'archivio credenziali di Windows.

### Cosa NON è (per ora)

- Non è multipiattaforma: solo Windows 10/11 a 64 bit. *Aggiornato il 2026-12-07 (ADR-0009):* anche macOS su Apple Silicon, in una prima versione ridotta (RDP solo in finestra esterna).
- Non è un client RDP o SSH scritto da zero: usa i motori già presenti in Windows (vedi §5 e §6).
- Non ha sincronizzazione cloud, utenti, ruoli, database condiviso. Il file delle connessioni è locale (si può mettere in una cartella sincronizzata, a scelta di chi usa).

## 2. Cosa prendiamo da mRemoteNG e cosa lasciamo

mRemoteNG è scritto in C# / WinForms. Per RDP incorpora il controllo ActiveX di Microsoft (lo stesso motore di `mstsc.exe`), per SSH incorpora la finestra di PuTTY, per VNC una libreria .NET. Salva tutto in `confCons.xml`.

| Di mRemoteNG | In HostCon |
|---|---|
| Albero di cartelle e connessioni | **Sì**, è il cuore. Cartelle annidate, trascinamento, preferiti. |
| Sessioni a schede nella stessa finestra | **Sì**. Più «apri in finestra separata» e schermo intero. |
| Ereditarietà delle proprietà dalla cartella | **Sì, ma semplice**: una cartella può dare credenziali e poche impostazioni ai figli. Niente interruttore di ereditarietà per ogni singolo campo. |
| Griglia «Config» con ~80 proprietà | **No**. Una scheda con 5–6 campi (nome, indirizzo, protocollo, porta, credenziali, note) e una sezione «Avanzate» richiusa. |
| Credenziali dentro il file XML cifrato | **No**. Profili di credenziali riusabili, salvati nell'archivio credenziali di Windows. |
| Strumenti esterni (ping, tracert, script) | **Sì, dopo**: pochi strumenti già pronti, più quelli definiti dall'utente. |
| Pannelli agganciabili, layout multipli, temi complessi | **No**. Tema chiaro e scuro, basta. |
| 10 protocolli | **Per gradi**: RDP, SSH → VNC, Telnet, web → il resto solo se serve. |
| — | **In più**: ricerca rapida da tastiera (Ctrl+K), importazione da `confCons.xml` e da file `.rdp`, stato raggiungibile/non raggiungibile accanto all'host. |

## 3. Linguaggio: Rust, confermato

| | Rust | C# / .NET 10 (WinForms/WPF) | Tauri (Rust + WebView2) | C++ / Win32 | Go |
|---|---|---|---|---|---|
| Avvio e memoria | ottimi | buoni, ma runtime .NET (o exe grande se incluso) | mediocre: un processo browser per la finestra | ottimi | buoni |
| Distribuzione | un `.exe`, niente da installare | serve .NET oppure exe di decine di MB | exe piccolo, ma serve WebView2 | un `.exe` | un `.exe` |
| RDP incorporato | a mano, via COM (confermato, vedi `spike-rdp-incorporato.md`) | **il più facile** (è la strada di mRemoteNG) | a mano, come Rust | a mano, ma è casa sua | scomodo |
| Terminale SSH | librerie mature (`alacritty_terminal`) | poche scelte buone | ottimo (`xterm.js`) | da scrivere | poche scelte |
| Sicurezza della memoria | sì | sì | sì | no | sì |
| Continuità con RUP | **stessa toolchain, stesse regole** (`fmt`, `clippy`, `cargo deny`) | no | in parte | no | no |

**Scelta: Rust.** È quello che rende l'app «rapida e non pesante» senza rinunce, e riusa mestiere e regole di RUP.

Il prezzo va detto chiaro: **C# renderebbe più semplice l'unica parte difficile, l'RDP dentro la scheda**, perché Microsoft fornisce il controllo già pronto per .NET. In Rust quella parte va ospitata a mano. Per questo la prova dell'RDP incorporato è una issue a sé, messa presto in roadmap, e c'è sempre la via di riserva (aprire `mstsc.exe`), che funziona comunque. Se la prova fallisse, la decisione si riapre in `DECISIONS.md` prima di proseguire.

## 4. Interfaccia: egui (eframe)

| | egui / eframe | Slint | iced | Tauri | Win32 puro |
|---|---|---|---|---|---|
| Peso | leggero | leggero | leggero | pesante | minimo |
| Velocità di sviluppo | **alta** | media (linguaggio suo) | media | alta | bassa |
| Albero, schede, ricerca, moduli | pronti | pronti | in parte | pronti | tutto a mano |
| Licenza | MIT / Apache-2.0 | GPL, oppure gratuita con vincoli, oppure a pagamento | MIT | MIT / Apache-2.0 | — |
| Ospitare una finestra nativa (RDP) dentro | sì, finestra figlia sopra l'area della scheda (confermato) | sì | sì | sì, più delicato | naturale |

**Scelta: `eframe` (egui).** Licenza pulita, si costruisce in fretta, ridisegna solo quando succede qualcosa (a riposo non consuma). L'aspetto «da app nativa» non è il suo forte, ma per un'interfaccia volutamente minimale è un limite accettabile; lo stile si definisce una volta in un modulo `theme`.

Versioni viste oggi su crates.io: `eframe 0.38`, `windows 0.101`, `alacritty_terminal 0.26`, `keyring 4.2`, `ironrdp 0.17`, `russh 0.66`.

## 5. RDP: tre strade, usate in quest'ordine

1. **`mstsc.exe` esterno** — HostCon scrive un file `.rdp` temporaneo e lancia il client di Windows; le credenziali passano dall'archivio credenziali di Windows (voce `TERMSRV/<host>`). Si fa in pochi giorni, funziona con tutto (NLA, gateway, più schermi, appunti, dischi). Difetto: la sessione è una finestra a parte, non una scheda. **È la prima connessione funzionante e resta per sempre come «Apri in finestra esterna».**
2. **Controllo ActiveX di Microsoft dentro la scheda** (`MsTscAx`, lo stesso motore di `mstsc`) — è quello che fa mRemoteNG. In Rust va ospitato via COM con il crate `windows`; la via più corta è la classe finestra `AtlAxWin` di `atl.dll`, che fa da contenitore. **Confermato dallo spike del 2026-12-07** (`docs/spike-rdp-incorporato.md`): creazione del controllo, eventi, ridimensionamento, sessione vera con immagine e tastiera, convivenza con la finestra di egui. Restano per la issue #8 la riconnessione e il ridimensionamento vero della sessione.
3. **IronRDP** (client RDP in Rust puro, di Devolutions, MIT/Apache-2.0) — nessuna dipendenza da ActiveX e disegno dentro la nostra finestra, ma meno completo del motore Microsoft. **Non adesso**: alternativa da valutare solo se la strada 2 si rivela fragile.

## 6. SSH: il terminale dentro la scheda

1. **`ssh.exe` di Windows dentro uno pseudo-terminale (ConPTY), disegnato da noi** con `alacritty_terminal` — chiavi, agente, `~/.ssh/config`, salti (`ProxyJump`) funzionano già perché è l'OpenSSH di sistema. Lo stesso meccanismo apre anche Telnet, PowerShell remoto, WSL, seriale e qualsiasi programma a riga di comando: **un solo componente «terminale» per molti protocolli**. È la scelta.
   - Il disegno del terminale in egui lo scriviamo noi: `egui_term` è ferma a egui 0.31. Verificato con lo spike della issue #9 (`docs/spike-terminale.md`).
   - La password SSH non si può passare a `ssh.exe` in modo pulito: si spinge sulle chiavi; per le password, si digita nel terminale oppure si passa al punto 2.
2. **`russh`** (SSH in Rust puro) — pieno controllo (password dall'archivio, SFTP, inoltri di porta), ma tutto da gestire noi. Seconda fase, solo se le password salvate per SSH diventano un'esigenza vera.
3. **Aprire Windows Terminal / PuTTY esterno** — via di riserva, costo quasi nullo, come `mstsc` per RDP.

## 7. Dati e credenziali

- **Connessioni**: un file leggibile (`connections.toml`) in `%APPDATA%\HostCon\`, con cartelle, host, protocollo, porta, note e il *nome* del profilo credenziali. Nessun segreto dentro: si può copiare, mettere sotto backup o in una cartella sincronizzata senza rischi. Scrittura atomica (file temporaneo + rinomina) e una copia `.bak` dell'ultima versione buona. Per traslocare su un altro PC, «Esporta…» scrive un file `.hostcon` cifrato con una password scelta dall'utente, password dei profili comprese (ADR-0010); si può anche esportare solo una parte di cartelle e connessioni, e allora vanno solo i profili che quella parte usa.
- **Credenziali**: profili riusabili («Amministratore dominio X», «root laboratorio») salvati nell'**archivio credenziali di Windows** (API `CredWrite` con il crate `windows`, modulo `secrets`), protetti dall'accesso dell'utente Windows. Un host punta a un profilo, oppure lo eredita dalla cartella.
- **Impostazioni** dell'app: `settings.toml` nella stessa cartella.
- **Importazione**: `confCons.xml` di mRemoteNG (struttura, host, protocolli; le password solo se il file non è protetto da una password personalizzata) e file `.rdp`.
- **Esportazione**: lo stesso `connections.toml`; le password non si esportano mai.

## 8. Architettura

Un solo crate per cominciare, diviso in moduli; si passa a un workspace solo quando serve.

```
src/
  main.rs          avvio, finestra
  app.rs           stato dell'interfaccia e ciclo di disegno
  ui/              barra laterale, schede, ricerca rapida, moduli, tema
  model/           cartelle, host, protocolli, ereditarietà (nessuna dipendenza da UI o Windows)
  store/           lettura/scrittura di connections.toml e settings.toml
  secrets/         profili credenziali sull'archivio di Windows
  session/         una sessione aperta = una scheda; tratto comune a tutti i protocolli
    rdp_external   mstsc.exe + file .rdp
    rdp_embedded   controllo ActiveX in finestra figlia
    terminal       ConPTY + alacritty_terminal (SSH, Telnet, PowerShell…)
    external       strumenti e programmi esterni
  import/          mRemoteNG, .rdp
```

Regole di fondo:

- `model` e `store` non conoscono né egui né Windows: si provano con test unitari veloci.
- Tutto il codice `unsafe` e COM sta in `session/rdp_embedded` e in pochi moduli dichiarati; il resto del crate è `#![forbid(unsafe_code)]` dove possibile.
- Niente runtime asincrono finché non serve: lavori lunghi (controllo raggiungibilità, lettura del terminale) su thread con canali verso l'interfaccia.

## 9. L'interfaccia in breve

```
┌──────────────────────────────────────────────────────────────┐
│ 🔍 Cerca o connetti… (Ctrl+K)                        ⚙      │
├───────────────┬──────────────────────────────────────────────┤
│ ★ Preferiti   │ [srv-dc01 ×] [web-01 ×] [+]                  │
│ ▾ Clienti     │                                              │
│   ▾ Rossi     │                                              │
│     ● srv-dc01│          sessione RDP / terminale SSH        │
│     ○ nas     │                                              │
│ ▸ Laboratorio │                                              │
│ + Nuovo       │                                              │
└───────────────┴──────────────────────────────────────────────┘
```

- **Doppio clic o Invio** apre la sessione. **Ctrl+K**: si scrive un pezzo di nome o indirizzo, Invio connette.
- **Connessione al volo**: nella ricerca si scrive `rdp 10.0.0.5` o `ssh root@host` senza salvare nulla.
- Tasto destro: Connetti, Apri in finestra esterna, Modifica, Duplica, Sposta, Elimina.
- La barra laterale si richiude; con una sessione a schermo intero resta solo una linguetta in alto.
- Pallino pieno/vuoto: host raggiungibile o no (controllo della porta, leggero e disattivabile). Scelte nel dettaglio in ADR-0006.

## 10. Rischi

| Rischio | Quanto | Come lo teniamo sotto controllo |
|---|---|---|
| RDP incorporato in Rust più difficile del previsto | alto | spike dedicato e presto; `mstsc` esterno sempre disponibile; IronRDP come piano C |
| Tastiera e fuoco tra egui e la finestra RDP | medio | parte dello spike; schermo intero come modalità sicura |
| Terminale: disegno e prestazioni in egui | medio | spike; via di riserva Windows Terminal esterno |
| Password SSH con `ssh.exe` | basso | chiavi consigliate; `russh` in seconda fase |
| Aggiornamenti di egui che rompono l'API (è alla 0.x) | basso | versione fissata in `Cargo.toml`, aggiornamenti in PR dedicate |
| Minuti di GitHub Actions (repository privato, runner Windows) | basso | CI essenziale, cache di cargo |

## 11. Roadmap

| Tappa | Contenuto | Risultato |
|---|---|---|
| **M0 — Fondamenta** | scheletro del progetto, CI, modello dati e salvataggio, interfaccia base (albero, ricerca, schede vuote) | l'app si apre e gestisce l'elenco degli host |
| **M1 — Prima connessione** | profili credenziali, RDP con `mstsc` esterno, SSH esterno | **già utile ogni giorno** al posto di mRemoteNG per aprire le sessioni |
| **M2 — Sessioni a schede** | spike e poi RDP incorporato; terminale incorporato per SSH | l'esperienza «tutto in una finestra» |
| **M3 — Migrazione e comodità** | importazione da mRemoteNG e `.rdp`, stato raggiungibile, impostazioni, tema, scorciatoie | si può abbandonare mRemoteNG |
| **M4 — Distribuzione** | installer, aggiornamenti, altri protocolli (VNC, Telnet, web, strumenti esterni) | pronta da dare ad altri |

Ogni riga diventa una o più Issue su GitHub; l'ordine è quello della tabella.

## 12. Cosa arriva da RUP e da violinux

- **Da RUP**: la toolchain Rust e i controlli (`cargo fmt`, `clippy -D warnings`, `cargo test`, `cargo deny`), il flusso Issue → ramo → PR → merge, le decisioni in `DECISIONS.md` (ADR brevi), il `CHANGELOG.md`, la regola delle lingue (codice in inglese, testi per l'utente in italiano), il marcatore **[DA VERIFICARE]**, la politica sulle licenze, l'esperienza dell'installer `Setup.exe`.
- **Da violinux**: i kit sono PHP 8 + MySQL per siti su hosting condiviso, quindi **il codice non è riusabile** in un'app desktop Rust. Riusiamo il metodo (convenzioni scritte una volta, «cosa fa / cosa non fa» per ogni modulo) e, per il tema chiaro, la **palette dei design token** (`TOKENS.md`: fondo `#f4f2ee`, superfici `#fffefb`, scuro `#1b1815`, semantici verde/ambra/rosso) come punto di partenza, da confermare quando si disegna il tema.
