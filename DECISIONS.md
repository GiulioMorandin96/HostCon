# Decisioni (ADR brevi)

Formato: contesto, decisione, conseguenze. Una decisione non si cancella: si supera con una nuova che la cita. I dettagli e i confronti stanno in `docs/analisi.md`.

## ADR-0001 — Rust con eframe/egui (2026-12-07)

**Contesto.** Serve un'app Windows rapida e leggera, distribuita come un solo `.exe`. Alternative valutate: C#/.NET, Tauri, C++/Win32, Go; per l'interfaccia Slint, iced, Win32 puro.

**Decisione.** Rust stable con `eframe` (egui). Solo Windows 10/11 a 64 bit.

**Conseguenze.** Avvio immediato, nessun runtime, stessa toolchain e stessi controlli di RUP. Il controllo RDP di Microsoft non ha un'integrazione pronta come in .NET: va ospitato a mano (ADR-0002). Se quella strada fallisce, questa decisione si riapre prima di proseguire.

## ADR-0002 — RDP: prima `mstsc` esterno, poi controllo ActiveX incorporato (2026-12-07)

**Contesto.** Scrivere un client RDP è fuori discussione; il motore Microsoft è già su ogni Windows.

**Decisione.** (1) Subito: file `.rdp` temporaneo senza password + `mstsc.exe`, credenziali dall'archivio di Windows. Resta per sempre come «Apri in finestra esterna». (2) Poi: controllo ActiveX `MsTscAx` in una finestra figlia dentro la scheda (confermato dallo spike). (3) IronRDP solo come alternativa se (2) si rivela fragile.

**Esito dello spike (2026-12-07).** Creazione, comandi, eventi, posizione e ridimensionamento del controllo dentro la finestra egui funzionano, e una sessione vera verso un PC Windows 11 è stata provata a mano (immagine, tastiera, nascondi/mostra, chiusura). La domanda «Rust o C#» è chiusa: Rust. Dettagli in `docs/spike-rdp-incorporato.md`.

**Conseguenze.** L'app è utile già alla tappa M1. Tutto il codice COM/`unsafe` resta confinato in `session/rdp_embedded`.

**Applicazione del punto (1) (issue #5).**
- Il file `.rdp` (`session/rdp_file.rs`) contiene indirizzo, utente, schermo intero (di serie) o finestra, tutti gli schermi, appunti, gateway; mai la password. Il controllo del certificato resta attivo (`authentication level:i:2`: avvisa e lascia decidere). Va in `%TEMP%\HostCon\` e si cancella quando `mstsc` si chiude; i resti di un'esecuzione interrotta si cancellano all'avvio.
- Utente e password del profilo vanno nella voce `TERMSRV/<indirizzo>` dell'archivio credenziali, di tipo «dominio», marcata con il commento `HostCon` e valida solo fino alla disconnessione da Windows. **Alla chiusura di `mstsc` HostCon la cancella**, ma solo se l'ha scritta lui: una voce già presente e non sua (per esempio «Ricorda credenziali» di `mstsc`) non viene sovrascritta né cancellata, salvo che per quell'host sia attiva la spunta «Usa sempre il profilo» (spenta di serie): allora HostCon la toglie da Gestione credenziali, per sempre, e usa il profilo; in quel caso `mstsc` usa quella e HostCon lo dice, ma solo se l'utente salvato è diverso da quello del profilo (`MicrosoftAccount\<utente>` conta come `<utente>`).
- `mstsc.exe` si avvia da `%SystemRoot%\System32`, non dal `PATH`. Il lavoro (credenziale, file, attesa) gira su un thread per connessione.
- **Confermato da Giulio (2026-12-07)** con una sessione vera: nessuna richiesta di password, `mstsc` resta aperto per tutta la sessione e alla chiusura la voce `TERMSRV` sparisce. **[DA VERIFICARE]** che con una porta diversa da 3389 cerchi comunque `TERMSRV/<indirizzo>` senza porta.

**Applicazione del punto (2) (issue #8).**
- Doppio clic su un host RDP: scheda con il controllo `MsTscAx` in una finestra figlia della finestra principale (`session/rdp_embedded.rs`, unico modulo COM). Il resto dell'app vede solo il tratto `EmbeddedSession` (`session/embedded.rs`, puro e provato con test), così i test usano una sessione finta.
- La password del profilo va direttamente al controllo (`ClearTextPassword`): niente `TERMSRV`, niente file. Senza profilo il controllo chiede le credenziali da sé. Certificato: `AuthenticationLevel = 2`, come nel file `.rdp` (avvisa, decide l'utente). Riconnessione automatica del controllo attiva.
- La finestra figlia si mostra solo per la scheda davanti e si nasconde con la Dashboard e con le finestre di dialogo (le coprirebbe). Gli eventi del controllo svegliano egui (`request_repaint`): a riposo nessun ridisegno.
- Dopo l'accesso il desktop remoto segue la dimensione della scheda (`UpdateSessionDisplaySettings`, con la scala dello schermo) quando la scheda resta ferma per 400 ms; nel frattempo `SmartSizing` scala l'immagine. Un server che rifiuta tiene la sua dimensione, scalata. A schermo intero il controllo non scala: il desktop remoto prende la dimensione del monitor (eventi `OnEnterFullScreenMode`/`OnLeaveFullScreenMode`) e torna a quella della scheda all'uscita.
- Fine sessione: se l'ha chiusa l'utente (dal controllo, o disconnessione/disconnetti dal menu Start remoto) la scheda si chiude; altrimenti resta con il motivo (`GetErrorDescription`) e «Riconnetti», «Apri in finestra esterna», «Chiudi». **[DA VERIFICARE]** i codici che dà una vera disconnessione dal menu Start.
- Se la finestra non può ospitare il controllo, la sessione si apre in `mstsc` e la barra in basso lo dice. «Apri in finestra esterna» resta nel menu della connessione e nella barra della scheda (chiude la scheda e apre `mstsc`). **[DA VERIFICARE]** gateway nel controllo (`TransportSettings2`).
- Dipendenze aggiunte: `raw-window-handle` (già nell'albero tramite eframe) per l'handle della finestra, `windows-core` (stessa famiglia di `windows`) per le macro dell'oggetto che riceve gli eventi, e alcune feature di `windows` (COM, OLE, VARIANT, LibraryLoader). Solo collegamenti alle API di sistema.

## ADR-0003 — SSH: `ssh.exe` di sistema in ConPTY, terminale disegnato da noi (2026-12-07)

**Contesto.** Servono chiavi, agente, `~/.ssh/config` e salti senza reimplementarli.

**Decisione.** Un componente «terminale» (ConPTY + `alacritty_terminal`) che esegue `ssh.exe`; lo stesso componente serve Telnet, PowerShell remoto e altri programmi a riga di comando. `russh` solo in una seconda fase, se servono password SSH salvate o SFTP.

**Conseguenze.** Un solo componente per molti protocolli. Le password SSH non vengono passate in automatico: si spinge sulle chiavi. Il disegno del terminale in egui è confermato dallo spike della issue #9 (`docs/spike-terminale.md`): disegno nostro, `egui_term` scartato perché fermo a egui 0.31.

**Applicazione (issue #10).**
- Doppio clic su un host SSH: scheda con `ssh.exe` in una pseudo-console, disegnata da noi (`session/terminal.rs` per processo e griglia, `terminal_view.rs` per disegno e input, `session/terminal_keys.rs` e `session/palette.rs` puri, con test). La stessa connessione riapre la sua scheda; più terminali insieme, ognuno col suo thread.
- **Ciclo di lettura nostro**, non l'`EventLoop` di `alacritty_terminal`: quello legge l'uscita una volta sola quando il programma finisce, e le ultime righe (l'errore di `ssh`) si potevano perdere. Il nostro, dopo la fine, continua a leggere finché l'uscita tace per 200 ms (al massimo 2 s). Usa `polling` (già nell'albero tramite `alacritty_terminal`) per aspettare senza girare a vuoto: a riposo nessun lavoro.
- `session/terminal` è un nuovo modulo che dichiara `unsafe`: la registrazione delle pipe presso `polling` (richiesta da `alacritty_terminal`) e `ToUnicodeEx` per AltGr (egui scarta il testo quando Ctrl è premuto, e Windows segnala AltGr come Ctrl+Alt).
- Fine del programma: codice 0 (per esempio `exit` sull'host) chiude la scheda, come Windows Terminal; altrimenti la scheda resta con l'ultima uscita (che si può ancora selezionare e copiare), il codice, «Riconnetti», «Apri in finestra esterna», «Chiudi». Chiudere la scheda chiude la pseudo-console e con lei `ssh`.
- Password: stessa via di `SSH_ASKPASS` della finestra esterna, con il solo nome del profilo nell'ambiente di `ssh`.
- Tastiera: con un terminale in primo piano vanno al programma anche Tab, frecce, Esc, Ctrl+K (non apre la ricerca), Ctrl+Q e Ctrl +/− (le scorciatoie di egui per uscire e ingrandire sono spente finché il terminale è davanti; per il resto dell'app resta la Issue #23). Ctrl+C copia se c'è una selezione, altrimenti interrompe; Ctrl+X uguale con il carattere di Ctrl+X.
- Appunti: accesa la funzione `clipboard` di eframe (porta `arboard`), così copia e incolla usano gli appunti di Windows, nel terminale e nei campi di testo (Issue #24).
- Il grassetto si rende con il colore chiaro (gli otto colori normali diventano i brillanti), perché il font monospazio di egui non ha la variante grassetto. Non fatti: clic del mouse inviati al programma (`htop`, `mc`), caratteri larghi (CJK, emoji) disegnati bene.

**Via di riserva (issue #6).** Prima del terminale incorporato, e poi per sempre come «finestra esterna»: `ssh.exe` di sistema (`%SystemRoot%\System32\OpenSSH`) in una nuova scheda di Windows Terminal, o in una console propria se Windows Terminal non c'è. Per host si possono dare solo utente e file della chiave (in «Avanzate»); senza utente vale quello del profilo, poi quello che sceglie OpenSSH. Password: se l'host ha un profilo, `ssh` parte con `SSH_ASKPASS` che punta a `hostcon.exe` (`SSH_ASKPASS_REQUIRE=force`) e con il solo *nome* del profilo nell'ambiente (`HOSTCON_SSH_PROFILE`); quando `ssh` chiede la password, HostCon la legge dall'archivio di Windows e la passa su una pipe. Mai su file, riga di comando o variabili d'ambiente. Un tentativo solo (`NumberOfPasswordPrompts=1`), per non ripetere una password sbagliata. Le domande sì/no (chiave host nuova) diventano una finestra Sì/No per l'utente: mai una risposta automatica. Passphrase e altri codici non si rispondono. Verificato: l'OpenSSH di Windows usa `SSH_ASKPASS` e Windows Terminal passa l'ambiente alla nuova scheda. L'indirizzo va dopo `--` e non può cominciare con «-», così nessun valore diventa un'opzione di `ssh`; il controllo della chiave host resta quello di OpenSSH. **[DA VERIFICARE]** su Windows Terminal: percorsi della chiave con spazi.

## ADR-0004 — Nessun segreto su file (2026-12-07)

**Contesto.** mRemoteNG tiene le password nel file delle connessioni, cifrate con una password spesso lasciata a quella di serie.

**Decisione.** `connections.toml` contiene solo dati non segreti e il nome del profilo credenziali. I segreti stanno nell'archivio credenziali di Windows.

**Conseguenze.** Il file si può copiare e sincronizzare senza rischi. Le credenziali non migrano da un PC all'altro con il file: vanno reinserite (o importate) sul nuovo PC.

**Applicazione (issue #4).** Modulo `secrets`: un profilo è una voce generica dell'archivio credenziali, `HostCon/profilo/<nome>`, con utente e password; l'elenco dei profili si legge dall'archivio stesso, quindi il formato di `connections.toml` non cambia. Si usano le API `CredRead`/`CredWrite`/`CredEnumerate` con il crate `windows` (lo stesso che servirà per l'RDP incorporato) invece di `keyring`, che non elenca le voci. Il divieto di `unsafe` passa da `forbid` a `deny` a livello di crate, così i soli moduli dichiarati possono usarlo. Host e cartelle che nominano un profilo assente su questo PC lo mostrano come «non trovato».

## ADR-0005 — Importazione da mRemoteNG e da file `.rdp` (2026-12-07)

**Contesto.** Chi arriva da mRemoteNG ha centinaia di connessioni in `confCons.xml`, con le password cifrate dentro il file; chi usa Desktop remoto ha file `.rdp` sparsi. Ricrearle a mano non è pensabile.

**Decisione.** Modulo `import`, puro e con test: legge i file, prepara un *piano* (cartelle, connessioni, profili, scartate) che l'utente vede prima di confermare, e solo alla conferma lo applica al catalogo e all'archivio credenziali.
- **mRemoteNG.** Si leggono cartelle, nome, indirizzo, protocollo (RDP, SSH1/SSH2; gli altri si scartano e si elencano), porta (solo se non è quella di serie), descrizione come note, preferito, utente/dominio/password con l'ereditarietà dalla cartella, gateway RD e appunti. Tutto va in una nuova cartella «mRemoteNG» (con «(2)», «(3)»… se c'è già), così un'importazione sbagliata si toglie in un colpo.
- **Password di mRemoteNG.** Si decifrano solo se il file usa la password di serie di mRemoteNG (si verifica con l'attributo `Protected`): AES-256-GCM con chiave PBKDF2-HMAC-SHA1 (i file attuali) o AES-128-CBC con chiave MD5 (i file vecchi). Verificato con un campione pubblico di mRemoteNG. Con una password personalizzata le connessioni si importano senza password e l'anteprima lo dice; un file cifrato per intero con password personalizzata si rifiuta con la spiegazione. HostCon non chiede la password del file: un caso in più, per ora non serve.
- **Dove vanno le password.** Ogni coppia utente+password diversa diventa *un* profilo di credenziali nell'archivio di Windows, chiamato come l'utente; un profilo già esistente con lo stesso utente e la stessa password si riusa. In memoria la password sta in un tipo `Secret` che non si stampa mai (`Debug` la nasconde) e non arriva mai nel catalogo, nei messaggi o nei log.
- **File `.rdp`.** Indirizzo e porta (anche IPv6), gateway, finestra/schermo intero, tutti gli schermi, appunti; nome della connessione = nome del file; vanno in cima, fuori dalle cartelle. L'utente si nota ma non si importa: la `password 51` è legata all'account Windows che ha salvato il file e HostCon non la legge.
- **Interfaccia.** «Importa…» nella barra in alto, accanto a «Dashboard», apre la finestra «Apri» di Windows (più file insieme, parte da `%APPDATA%\mRemoteNG` se c'è); trascinare i file sulla finestra fa lo stesso. Finestra e lettura girano su un thread a parte; l'anteprima mostra i conteggi e, in «Dettagli», l'elenco. Il catalogo si cambia su una copia, tenuta solo se tutto è andato.

**Dipendenze nuove.** `roxmltree` (lettura XML, sola lettura, nessuna dipendenza), e i crate RustCrypto `aes-gcm`, `cbc`, `aes`, `pbkdf2`, `sha1`, `md-5`, `base64`: solo decifrare, implementazioni pure Rust, MIT/Apache-2.0. Alternativa scartata: le API CNG di Windows (`BCryptDecrypt`), che avrebbero evitato i crate ma portato altro codice `unsafe` per un lavoro che si fa una volta.

**`unsafe`.** Nuovo modulo `file_dialog`, che dichiara `unsafe` per `GetOpenFileNameW` (la finestra «Apri» comune di Windows; il crate `rfd` sarebbe stato una dipendenza in più per una sola finestra).

## ADR-0006 — Stato raggiungibile, impostazioni, scorciatoie, connessione al volo (2026-12-07)

**Contesto.** Issue #12: sapere a colpo d'occhio quali host rispondono, poche impostazioni, tastiera, e aprire un host al volo senza salvarlo.

**Decisione.**
- **Raggiungibilità** (modulo `reachability`, solo `std::net`, nessuna dipendenza nuova). Un controllo è una connessione TCP alla porta dell'host (quella di serie del protocollo o quella scelta), aperta e chiusa subito: nessun accesso, nessun dato. Giri ogni 60 secondi, contati dalla fine del giro precedente, su al più 8 thread; attesa massima 2 secondi per host. Si controlla **solo mentre si vede la Dashboard** e solo con l'impostazione accesa: con una sessione davanti, o con l'impostazione spenta, nessun thread e nessun pacchetto. Gli host RDP con gateway non si controllano (non sono raggiungibili direttamente). Sul riquadro: pallino pieno verde se risponde, vuoto se no, niente se non ancora controllato; passando col mouse si legge la porta. Acceso di serie, come nell'analisi.
- **Impostazioni** in `%APPDATA%\HostCon\settings.toml` (modulo `settings`, lettura e scrittura in `store`, stessa scrittura atomica con `.bak`), con numero di versione: `version`, `reachability`, `theme` (`system`, `dark`, `light`). Un valore mancante prende quello di serie; un file illeggibile dà i valori di serie, lo dice e resta com'è finché non si salva. La schermata «Impostazioni» (pulsante nella barra in alto, accanto a «Dashboard», o Ctrl+,) mostra le due scelte e l'elenco delle scorciatoie.
- **Scorciatoie**: Ctrl+K cerca, Ctrl+N nuova connessione, Ctrl+Tab e Ctrl+Maiusc+Tab tra Dashboard e schede, Ctrl+F4 chiude la scheda, Ctrl+, impostazioni. Con un terminale davanti Ctrl+K, Ctrl+N e Ctrl+, vanno al programma (Ctrl+N è il comando successivo in bash); Ctrl+Tab e Ctrl+F4 no, perché nei terminali non servono. Ctrl+W non si usa: nella shell cancella la parola. In una sessione RDP i tasti vanno al PC remoto, quindi nessuna scorciatoia arriva a HostCon. Ctrl+Q resta per la #23.
- **Connessione al volo**: nella ricerca `rdp indirizzo[:porta]` oppure `ssh [utente@]indirizzo[:porta]` (anche IPv6 tra parentesi quadre). Compare il pulsante «Connetti a … senza salvarla» e Invio connette a quella invece che al primo risultato. L'host vive solo finché è aperta la sua scheda (id contati dall'alto, mai uguali a quelli del catalogo) e non ha profilo: Desktop remoto o `ssh` chiedono le credenziali. Un indirizzo che comincia con «-» non è accettato, così non diventa un'opzione di `ssh` o `mstsc`.

**Conseguenze.** Il controllo genera un po' di traffico verso gli host (una connessione al minuto ciascuno, solo con la Dashboard davanti) e può comparire nei log dei server come connessione chiusa subito; chi non lo vuole lo spegne. Nei test l'app parte con il controllo spento, e il test del pallino usa una porta aperta sul PC stesso.

## ADR-0007 — Installer, versione portabile e rilascio (2026-12-07)

**Contesto.** Issue #14: dare HostCon ad altri, con l'esperienza del `Setup.exe` di RUP, una versione che non si installa e un rilascio su GitHub. Da decidere: firma del codice e controllo degli aggiornamenti.

**Decisione.**
- **Installer NSIS** (`packaging/windows/hostcon.nsi`, licenza zlib, come RUP), compressione solo `zlib`: il modulo LZMA di NSIS è CPL-1.0, fuori dalle licenze ammesse. NSIS serve solo a costruire l'installer, non entra in HostCon.
- **Per utente, senza amministratore.** HostCon è un solo `.exe` che lavora con i dati dell'utente (`%APPDATA%\HostCon`, archivio credenziali dell'utente): non ha servizi né file di sistema, quindi va in `%LOCALAPPDATA%\Programs\HostCon`, con il collegamento nel menu Start dell'utente, quello sul desktop a scelta, e la voce in Impostazioni › App sotto `HKCU`. Niente richiesta UAC, e chi non è amministratore può installarlo. Un aggiornamento va nella cartella già usata. Uninstall toglie solo una cartella che contiene HostCon e basta: l'installer rifiuta una cartella non vuota.
- **HostCon aperto**: installer e disinstallatore non lo chiudono (si perderebbero le sessioni aperte); lo riconoscono perché il suo `.exe` non si apre in scrittura e chiedono di chiuderlo. In modalità silenziosa (`/S`) escono con codice 2.
- **Disinstallazione**: connessioni, impostazioni e profili di credenziali restano, salvo un «Sì» esplicito (il «No» è il tasto di serie, e in modalità silenziosa vale «No»). Col «Sì» il disinstallatore lancia `hostcon.exe --forget-profiles`, che toglie dall'archivio di Windows solo le voci `HostCon/profilo/…`, e cancella `%APPDATA%\HostCon`.
- **Versione portabile**: `HostCon-<versione>-portabile.zip` con il solo `hostcon.exe`; i dati stanno comunque in `%APPDATA%\HostCon`.
- **Versione** da `Cargo.toml` (numerazione semantica, si parte da 0.1.0), scritta anche nelle proprietà dell'`.exe`. `CHANGELOG.md` ha una sezione per versione.
- **Rilascio**: un tag `vX.Y.Z` avvia `.github/workflows/release.yml`, che controlla che tag e `Cargo.toml` coincidano, compila, scarica NSIS 3.13 verificandone lo SHA-256, costruisce installer e zip con i loro SHA-256, prova installazione e disinstallazione silenziose e pubblica il rilascio con la sezione del `CHANGELOG.md`. Una PR che tocca `packaging/` costruisce e prova gli stessi file, senza pubblicare.
- **Firma del codice: per ora no.** Un certificato costa e va custodito; finché HostCon gira tra pochi utenti, SmartScreen mostra «Windows ha protetto il PC» al primo avvio dell'installer, e si prosegue con «Ulteriori informazioni» › «Esegui comunque». Si riapre la questione se HostCon esce da questa cerchia.
- **Controllo aggiornamenti: no.** Sarebbe traffico di rete a riposo, contro la regola della leggerezza, e il repository è privato (senza credenziali l'app non vedrebbe i rilasci). Si aggiorna lanciando il nuovo installer, che mantiene cartella e dati. Confermato con la Issue #47, che ha scartato sia un repository pubblico solo per i rilasci sia il passaggio a repository pubblico: le Impostazioni mostrano la versione installata e «Cerca aggiornamenti», che apre soltanto la pagina dei rilasci nel browser predefinito (dove vale l'accesso dell'utente a GitHub). HostCon non fa nessuna richiesta di rete. Si riapre la questione se HostCon esce dalla cerchia di chi ha accesso al repository. *Superato dall'ADR-0011 (2026-12-08).*

**Conseguenze.** La prova «pulita su un Windows 11 appena installato» la fa la CI (macchina nuova a ogni giro); sul PC di sviluppo si sono provate installazione, aggiornamento, HostCon aperto e disinstallazione. La scelta «Sì, togli anche i dati» non si prova in automatico sul PC di sviluppo, perché cancellerebbe i profili veri.

## ADR-0008 — Anteprima del desktop remoto nelle schede (2026-12-07)

**Contesto.** Issue #43: riconoscere a colpo d'occhio la macchina giusta, con un'immagine del suo desktop sulla scheda della Dashboard. Da decidere: come prendere l'immagine, in che formato e dove tenerla, quando scattarla, e cosa fare dei dati che può mostrare.

**Decisione.**
- **Solo RDP nella scheda.** L'immagine si legge dalla finestra del controllo RDP (`session::rdp_embedded`), ridotta con GDI (`StretchBlt` in modalità `HALFTONE`); se la finestra non dà nulla si chiede al controllo di ridisegnarsi (`PrintWindow` con `PW_RENDERFULLCONTENT`). Mai dallo schermo: un'altra finestra sopra HostCon non finisce nell'immagine. Un'immagine tutta di un colore (nero, schermo vuoto) non vale. Le sessioni in finestra esterna (`mstsc`, VNC, web) e i terminali non hanno anteprima.
- **Quando.** 8 secondi dopo l'accesso, con la scheda davanti (fino a 3 tentativi se è ancora vuota); poi quando si lascia la scheda o la si chiude, se l'ultima ha più di 20 secondi. Niente timer a riposo: si scatta solo su questi momenti. Gli host aperti dalla ricerca non hanno scheda, quindi niente anteprima.
- **Dove e in che formato.** `%LOCALAPPDATA%\HostCon\previews\<id host>.bmp`: dati locali di questo PC, che si possono buttare, quindi non in `%APPDATA%` accanto alle connessioni. BMP a 24 bit al più 320×200 (circa 190 KB): si scrive e si legge con poche righe (modulo `preview`), senza una libreria di immagini. Scrittura e lettura su un thread a parte; all'avvio si leggono solo quelle degli host RDP e si cancellano i file di host che non ci sono più, perché gli id si riusano.
- **Riservatezza.** L'immagine può mostrare dati del PC remoto, ma non è una credenziale: resta su questo PC, fuori da `connections.toml`, dai log e dai backup dei file. Impostazione «Mostra l'anteprima delle sessioni» (`previews` in `settings.toml`, attiva di serie): spenta non ne scatta più e cancella la cartella. Eliminare un host, o cambiargli indirizzo o protocollo, cancella la sua.
- **Scheda.** Diventa 236×207: l'immagine 16:9 in alto, tagliata al centro se il desktop ha un'altra forma; senza immagine un riquadro scuro con la sigla del protocollo, così le schede restano tutte uguali.

**Conseguenze.** Le schede sono più alte: se ne vedono meno per schermata. Provato su Windows 11 con un server Windows: basta la lettura della finestra. [DA VERIFICARE] se su Windows 10, o con un server che disegna con la GPU, serve la seconda via; e se 8 secondi bastano a un server lento.

## ADR-0009 — macOS su Apple Silicon come seconda piattaforma (2026-12-07)

**Contesto.** Issue #55: Giulio vuole HostCon anche su Mac, distribuito come `.dmg`. Questo ADR supera la riga «Solo Windows 10/11 a 64 bit» dell'ADR-0001. Il resto dell'ADR-0001 resta: Rust con `eframe`/egui. Fino a qui il codice usava solo API di Windows, quindi su macOS non si compilava.

**Decisione.**
- **Piattaforme.** Windows 10/11 a 64 bit, come prima, e macOS 13 o successivo, solo su Apple Silicon (`aarch64-apple-darwin`). I Mac Intel e Linux restano fuori.
- **Windows non perde niente.** Ogni funzione per Windows resta com'è. Il codice di un solo sistema sta in moduli o funzioni con `#[cfg(windows)]` / `#[cfg(target_os = "macos")]`, scelti in un punto solo. `model`, `store`, `import`, il terminale disegnato e l'interfaccia restano comuni. Su Mac una funzione che non c'è non si mostra, per esempio «nella scheda» per RDP.
- **Prima versione Mac, ridotta.**
  - **Password:** Portachiavi di login dell'utente, con il crate `security-framework` (MIT/Apache-2.0, il più usato per le API di sicurezza di Apple, nessun codice C da compilare). Un profilo è una password generica con servizio `HostCon/profilo/<nome>` e account uguale all'utente, cioè lo stesso schema di nomi usato su Windows. Scartato `keyring`, che non elenca le voci, come già per Windows (ADR-0004).
  - **SSH e terminale:** `/usr/bin/ssh` in uno pseudo-terminale Unix (`alacritty_terminal` lo supporta), con lo stesso `SSH_ASKPASS` verso HostCon. Le domande sì/no diventano una finestra di sistema (`osascript`). Nella finestra esterna si usa il Terminale di macOS.
  - **RDP:** solo in finestra esterna. Il file `.rdp` temporaneo, senza password, si apre con «Windows App» di Microsoft (dal Mac App Store), che chiede e conserva la password da sé. Su Mac HostCon non passa la password a RDP: Windows App non legge credenziali da un altro programma. Niente RDP nella scheda e niente anteprima.
  - **VNC:** «Condivisione schermo» di macOS (`open vnc://…`), oppure il visualizzatore indicato nelle Impostazioni. **Web:** il browser predefinito (`open`). **Telnet:** solo se nel `PATH` c'è un `telnet`, che macOS non installa più; altrimenti un messaggio.
  - **Finestra «Apri» dell'importazione:** `osascript` (`choose file`), senza dipendenze. Trascinare i file sulla finestra funziona già.
  - **Icone delle cartelle a colori:** su Mac solo in bianco e nero. Le emoji di Apple non sono glifi COLR.
- **Dati.** Su Mac le connessioni e le impostazioni stanno in `~/Library/Application Support/HostCon`, con lo stesso formato e la stessa versione dei file di Windows. I file si possono quindi copiare da un sistema all'altro, mentre i profili delle credenziali vanno ricreati.
- **Pacchetto.** `HostCon-<versione>-macOS.dmg` con `HostCon.app`, costruito da `hdiutil` e `iconutil` di sistema, senza strumenti esterni. L'app ha solo la firma «ad hoc» (`codesign -s -`), che su Apple Silicon è obbligatoria e gratuita. Niente firma Developer ID e niente notarizzazione: costano 99 $ all'anno. Il primo avvio richiede quindi un passaggio in più, che sta nelle note di rilascio. Su macOS 15 e successivi: aprire una volta, poi «Impostazioni di Sistema» › «Privacy e sicurezza» › «Apri comunque». In alternativa, da Terminale: `xattr -dr com.apple.quarantine /Applications/HostCon.app`. Si riapre la questione se HostCon esce dalla cerchia di pochi utenti, come per la firma su Windows (ADR-0007).
- **CI.** Un job `macos-latest` (Apple Silicon) esegue clippy e i test a ogni PR. Il controllo dei formati resta su Windows. Su un repository privato i minuti macOS contano 10 volte quelli Linux: per questo c'è un solo job, con la cache di cargo. `cargo deny` controlla anche `aarch64-apple-darwin`. Un tag di rilascio costruisce sia l'installer Windows sia la `.dmg`.

**Conseguenze.** Il lavoro è diviso in Issue, una dietro l'altra: compilazione per piattaforma (#56), Portachiavi (#57), terminale SSH (#58), RDP esterno (#59), pacchetto `.dmg` (#60). Sul PC di sviluppo, Windows, il codice Mac si controlla con `cargo check --target aarch64-apple-darwin`; clippy e i test girano sul runner macOS della CI. Chi prova a mano su un Mac vero, prima del rilascio, è Robiovol, con un MacBook Pro M5. Fino a quelle prove, il comportamento su Mac è **[DA VERIFICARE]**, in particolare:
- il Portachiavi con un'app firmata solo «ad hoc», che potrebbe chiedere il permesso a ogni nuova versione;
- l'apertura del `.rdp` in Windows App;
- `SSH_ASKPASS` con `/usr/bin/ssh`.

## ADR-0010 — Esportazione di tutto, password comprese, in un file cifrato (2026-12-08)

**Contesto.** Issue #69: per passare a un altro PC (o Mac) Giulio vuole portarsi connessioni, impostazioni e credenziali in un colpo solo. L'ADR-0004 tiene le password fuori dai file e dice che vanno reinserite sul nuovo PC; questo ADR lo precisa senza cambiarne la regola: nessuna password **in chiaro** su file.

**Decisione.**
- **Un file, cifrato per intero.** «Impostazioni» › «Esporta…» scrive un file `.hostcon` con connessioni, cartelle, impostazioni e tutti i profili dell'archivio credenziali con le loro password. Tutto il contenuto, non solo le password, è cifrato con AES-256-GCM; la chiave viene da PBKDF2-HMAC-SHA256 (600 000 giri, valore OWASP) su una password scelta dall'utente al momento, almeno 8 caratteri, scritta due volte. Sale (16 byte) e nonce (12 byte) sono casuali a ogni esportazione; l'intestazione (`HOSTCON\0`, formato, giri, sale, nonce) è dato associato, quindi ogni modifica al file lo rende illeggibile. Il numero di giri sta nel file, così si può alzare senza cambiare formato.
- **Anche solo una parte (#81).** Di serie si esporta tutto; nella sezione richiusa «Cosa esportare» si possono togliere cartelle e connessioni. Le cartelle sopra ciò che è scelto vanno nel file comunque, perché struttura e profili ereditati restino. Se non si esporta tutto, dei profili vanno solo quelli nominati dalle cartelle e dalle connessioni nel file: una parte data a qualcun altro non porta con sé le altre password. Formato del file invariato.
- **La password non si salva e non si recupera.** Non finisce in nessun file, archivio o log; senza di essa il file non si apre. Gli errori non riportano mai il contenuto decifrato (un errore di TOML ne citerebbe una riga).
- **Importazione.** Il file si apre con «Importa…» (o trascinandolo sulla finestra): HostCon chiede la password, mostra cosa aggiungerà e solo alla conferma scrive. Su un HostCon senza connessioni tutto torna com'era, impostazioni comprese; altrimenti le connessioni vanno in una cartella nuova «HostCon importato», le impostazioni restano quelle presenti, e un profilo con lo stesso nome ma credenziali diverse non viene sovrascritto: l'importato prende un nome libero e le connessioni lo seguono.
- **Dipendenze.** `sha2` (RustCrypto, MIT/Apache-2.0, stessa famiglia di `sha1` già presente, pochi KB) e `getrandom` (già nell'albero tramite `aes-gcm`). Scartati `age` (più pesante, formato altrui) e Argon2 (crate in più per un'operazione rara).
- **Codice.** Modulo `export`, puro e con test (andata e ritorno, password sbagliata, file alterato, versione più nuova, conflitti di profili); la finestra «Salva» sta in `file_dialog`. Cifratura e decifratura girano su un thread, perché la derivazione della chiave è lenta apposta.

**Conseguenze.** Il file esportato è sicuro quanto la password scelta: chi lo ha in mano può provare password all'infinito, rallentato solo dai giri di PBKDF2. Va trattato come un segreto e cancellato dopo il trasloco; il testo della finestra lo dice. `connections.toml` e `settings.toml` non cambiano.

## ADR-0011 — Aggiornamenti dall'app, dai rilasci pubblici (2026-12-08)

**Contesto.** Issue #70: Giulio vuole aggiornare HostCon dall'app, senza scaricare e lanciare a mano il nuovo installer. Supera il punto «Controllo aggiornamenti: no» dell'ADR-0007 e la scelta della #47. Il repository resta privato, e senza credenziali l'app non vede i suoi rilasci.

**Decisione.**
- **Rilasci anche pubblici.** Il workflow di rilascio pubblica gli stessi file (installer, zip, dmg, `SHA256SUMS.txt`) e le stesse note anche in `GiulioMorandin96/HostCon-releases`, un repository pubblico che contiene solo i rilasci. Il codice resta privato. HostCon legge da lì senza credenziali, quindi nessun token sta nell'app. Il workflow usa il segreto `RELEASES_TOKEN`, un token «fine-grained» che ha solo «Contents: read and write» su quel repository. Scartati: un token nell'archivio credenziali di ogni PC, da dare a ogni utente, e `gh release download`, che funziona solo dove GitHub CLI è installato e collegato.
- **Solo quando lo si chiede.** «Cerca aggiornamenti», in Impostazioni, legge `releases/latest/download/SHA256SUMS.txt` del repository pubblico e cerca il file di questo sistema (`HostCon-<v>-Setup.exe` o `HostCon-<v>-macOS.dmg`). Lo propone solo se la versione è più nuova. Niente controllo all'avvio né a intervalli: a riposo nessuna rete, come prima.
- **curl di sistema.** Le richieste le fa `curl.exe` di Windows 10/11 (`%SystemRoot%\System32`, mai quello trovato nel `PATH`) o `/usr/bin/curl` su Mac, solo in HTTPS, anche nei rinvii. Niente libreria HTTP o TLS in HostCon. Le richieste girano su un thread a parte e l'interfaccia non aspetta.
- **Integrità.** Il file scaricato va nella cartella temporanea (`HostCon-update`, svuotata a ogni aggiornamento). Se il suo SHA-256 non è quello di `SHA256SUMS.txt`, si cancella. Questo protegge da un file rovinato, non da chi controlla il repository pubblico, che potrebbe cambiare file e somme insieme: come per l'installer scaricato a mano, ci si fida dell'account GitHub. La firma del codice resta «per ora no» (ADR-0007). Lo SHA-256 lo calcola `sha2`, già presente per l'esportazione (ADR-0010): nessuna dipendenza nuova.
- **Installazione su Windows.** Si fa solo se accanto a `hostcon.exe` c'è `uninstall.exe`, cioè se HostCon è installato. Si lancia `Setup.exe /S /UPDATE` e HostCon si chiude, come con la X: le sessioni aperte si chiudono, e l'Impostazione lo dice accanto al pulsante. Con `/UPDATE`, l'installer aspetta fino a 30 secondi che `hostcon.exe` si liberi, aggiorna nella cartella di prima e riapre HostCon. Un file scaricato con curl non ha il segno «scaricato da Internet», quindi SmartScreen non lo ferma. La versione portabile non si sostituisce da sola: «Scarica» apre la pagina della nuova versione.
- **Installazione su Mac.** Si fa solo se HostCon gira dentro un `.app`. Uno script `sh`, in un gruppo di processi suo, aspetta che HostCon finisca, apre la dmg, mette la nuova `HostCon.app` al posto della vecchia (che tiene da parte finché la copia non è completa) e la riapre.

**Conseguenze.** Le note di rilascio e i file sono pubblici. Prima del primo rilascio con questa funzione vanno creati il repository pubblico (con un primo commit, perché `gh release create` ci crei il tag) e il segreto `RELEASES_TOKEN`. Le versioni fino alla 0.2.0 non hanno la funzione: si aggiornano ancora a mano, una volta. La CI prova `/UPDATE` con `hostcon.exe` tenuto aperto. **[DA VERIFICARE]** su un Mac vero: la sostituzione della `.app` in `/Applicazioni`, e se il Portachiavi chiede di nuovo il permesso dopo l'aggiornamento (firma «ad hoc», ADR-0009).

## ADR-0012 — Meno minuti di GitHub Actions (2026-12-08)

**Contesto.** Issue #87. Il repository è privato: i minuti di Actions sono 2.000 al mese, un minuto Windows ne vale 2, uno macOS 10, e ogni job si arrotonda al minuto intero. Nei primi 8 giorni di dicembre 2026 ne erano già andati circa 1.300: ogni PR costava circa 30 minuti (la CI girava sulla PR e di nuovo su `main` dopo il merge, ogni volta circa 4 di Windows, 10 di macOS e 1 di Linux) e ogni rilascio circa 48. Questo ADR supera la riga «CI» dell'ADR-0009, dove il job macOS girava a ogni PR.

**Decisione.**
- **`main` non si riprova.** Dopo uno squash merge `main` ha lo stesso albero che la PR ha già controllato, perché c'è una PR aperta alla volta e parte da `origin/main` aggiornato. La CI su `main` gira solo se cambiano `Cargo.toml`, `Cargo.lock` o `ci.yml`, per rifare la cache di cargo che le PR leggono. Solo `main` salva la cache: quelle salvate dalle PR non servono alle altre e riempiono i 10 GB del repository.
- **macOS solo con l'etichetta `macos`.** Si mette aprendo la PR (`gh pr create --label macos`) quando tocca codice `#[cfg(target_os = "macos")]`, il codice comune da cui dipende (`secrets`, `askpass`, `session/terminal`, `update`, `store`), le dipendenze, oppure è una PR di rilascio. Nelle altre PR il codice per Mac si controlla sul PC di sviluppo con `cargo check` e `cargo clippy` per `aarch64-apple-darwin`.
- **Solo documentazione, niente CI.** Una PR che cambia solo file `.md` o `docs/` non avvia nulla.
- **A mano.** `gh workflow run ci.yml --ref <ramo>` esegue tutti i job su un ramo, macOS compreso: serve se l'etichetta manca o se la cache è scaduta.
- **Rilasci raggruppati.** Un tag costa circa 48 minuti: si rilascia quando ci sono più modifiche pronte o quando lo chiede Giulio, non a ogni PR.

**Conseguenze.** Una PR costa circa 5 minuti, circa 15 con l'etichetta `macos`. I test su Mac non girano più a ogni PR: un test che si rompe solo su Mac si vede alla prima PR con l'etichetta, alla PR di rilascio o, al più tardi, nel workflow Release, che compila e avvia l'app su macOS prima di pubblicare. Scartati: rendere pubblico il repository (minuti gratuiti, ma il codice resta privato per scelta) e un runner ospitato sul PC di Giulio (da tenere acceso e aggiornato, e non copre macOS). Il consumo del mese si legge con `gh api "users/GiulioMorandin96/settings/billing/usage?year=<anno>&month=<mese>"`: le quantità sono minuti non ancora moltiplicati.

## ADR-0013 — `SSH_ASKPASS`: la password solo all'host giusto, e su Mac tramite la finestra principale (2026-12-13)

**Contesto.** Issue #90, dall'audit delle credenziali. Aggiorna il punto «Password» dell'ADR-0003 e la riga `SSH_ASKPASS` dell'ADR-0009. Fino a qui l'askpass rispondeva con la password del profilo a qualsiasi richiesta che finisse con «password:» e a chiunque lo avviasse con `HOSTCON_SSH_PROFILE`. Così la password poteva andare a un host di salto (`ProxyJump` in `~/.ssh/config`) o a un testo scelto dal server. Sul Mac, poi, qualsiasi programma dell'utente poteva farsi dare una password senza il permesso del Portachiavi, perché l'elemento si fida di HostCon.

**Decisione.**
- **Solo l'host della connessione.** HostCon mette nell'ambiente di `ssh` anche indirizzo (`HOSTCON_SSH_HOST`) e, se l'ha scelto lui, utente (`HOSTCON_SSH_USER`). La password si dà solo alle richieste che OpenSSH scrive per quell'host: `utente@indirizzo's password:` e, per keyboard-interactive, `(utente@indirizzo) …password:`. Il confronto ignora maiuscole e minuscole. Alle altre richieste non si risponde e quel tentativo di `ssh` fallisce. **[DA VERIFICARE]** il testo esatto con l'OpenSSH di Windows e di macOS. Con `HostName` in `~/.ssh/config`, `ssh` scrive il nome vero dell'host: la richiesta non corrisponde e la password non si dà.
- **Windows: come prima.** L'askpass legge il profilo nominato in `HOSTCON_SSH_PROFILE` dall'archivio credenziali. Non aggiunge nulla a quello che ogni programma dell'utente può già fare con `CredReadW`.
- **Mac: gettone e socket.** L'askpass non legge il Portachiavi. Per ogni sessione la finestra principale crea un gettone casuale di 32 byte (`HOSTCON_SSH_TOKEN`), che vale una sola risposta e per 10 minuti. Il gettone si consuma a ogni uso, anche se la richiesta non corrisponde. L'askpass manda gettone e richiesta su un socket Unix (`$TMPDIR/hostcon-askpass-<pid>.sock`, permessi 0600; il percorso sta in `HOSTCON_SSH_SOCKET`), e la finestra principale risponde con la password solo se il gettone vale e la richiesta è per il suo host. Il socket e il suo thread partono alla prima sessione SSH con un profilo e aspettano senza lavorare a riposo. Senza HostCon aperto l'askpass non risponde.
- Solo `std` (`UnixListener`) e `getrandom`, già presente: nessuna dipendenza nuova.

**Conseguenze.** Un programma dell'utente che legge l'ambiente di `ssh` mentre questo aspetta la password potrebbe usare il gettone per primo: in quel caso `ssh` non riceve nulla e il tentativo fallisce. Il rischio resta limitato a pochi istanti e a un solo host. Su Mac, chiudere HostCon con un terminale esterno ancora alla richiesta della password lo lascia senza risposta.

## ADR-0014 — Repository pubblico, licenza MIT, contributi esterni (2026-12-15)

**Contesto.** Issue #99. Giulio vuole accettare Issue e PR da altri. Supera il punto «Scartati: rendere pubblico il repository» dell'ADR-0012. Prima del passaggio è stata controllata tutta la cronologia che diventa visibile (rami, tag, `refs/pull/*` delle PR unite, file cancellati, immagini, Issue, commenti e note dei rilasci): nessuna password, chiave, token o host reale.

**Decisione.**
- **Licenza MIT** (`LICENSE`, `license = "MIT"` in `Cargo.toml`): corta, compatibile con tutte le licenze ammesse in `deny.toml`. I contributi entrano con la stessa licenza.
- **Regole per chi contribuisce** in `CONTRIBUTING.md`, modelli per Issue e PR in `.github`. Chi contribuisce da un fork chiama il ramo `<utente>/<numero>-<funzione>`.
- **`main` protetto** da una regola del repository: si entra solo da PR, con i controlli `fmt, clippy, test` e `cargo deny` verdi e la revisione del proprietario del codice (`.github/CODEOWNERS`). Giulio, come amministratore, può unire le proprie PR senza una seconda revisione e quelle di sola documentazione, che non avviano la CI; il push diretto su `main` resta vietato a tutti.
- **Actions dei fork solo dopo approvazione**, per ogni contributore esterno. I segreti (`RELEASES_TOKEN`) si usano solo sui tag e le PR da fork non li ricevono.
- **Segnalazioni di sicurezza in privato** con «Report a vulnerability» di GitHub, non nelle Issue.

**Conseguenze.** Il codice e la cronologia sono visibili a tutti, compreso l'indirizzo email di Giulio nei commit più vecchi (accettato: toglierlo richiederebbe di riscrivere la storia, e i `refs/pull/*` non si riscrivono). Su un repository pubblico i runner standard di Actions sono gratuiti: le regole dell'ADR-0012 restano finché Giulio non decide di rivederle. `HostCon-releases` resta la fonte degli aggiornamenti (ADR-0011).
