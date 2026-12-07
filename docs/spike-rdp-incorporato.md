# Spike: RDP incorporato in una scheda (issue #7)

Data: 2026-12-07. Codice: `spikes/rdp-embedded/` (da buttare: serve solo a rispondere alla domanda).

## Domanda

Si può ospitare il controllo RDP di Microsoft (`MsTscAx`, il motore di `mstsc.exe`) dentro una finestra egui scritta in Rust, senza .NET?

## Risposta in breve

**Sì.** Il controllo si crea, si pilota, si posiziona e parla con noi, e una sessione vera verso un PC Windows 11 funziona dentro la finestra: immagine, tastiera, nascondi/mostra e chiusura, provati a mano da Giulio il 2026-12-07.

## Come è fatto

- **Contenitore**: la classe finestra `AtlAxWin` di `atl.dll` (presente in Windows). Si crea una finestra figlia della finestra egui passando come nome il ProgID `MsTscAx.MsTscAx`: il contenitore crea e attiva il controllo. Niente contenitore COM scritto a mano.
- **Comandi**: via `IDispatch`, per nome (`Server`, `UserName`, `AdvancedSettings9.ClearTextPassword`, `Connect`, `Disconnect`…). Non servono librerie di tipi né codice generato.
- **Eventi**: un oggetto nostro registrato sul punto di connessione `IMsTscAxEvents` (IID `336D5562-EFA8-482E-8CB3-C5C0FC7A7DB6`). Il controllo pretende quell'IID esatto: un `IDispatch` semplice non basta.
- **Posizione**: egui riserva l'area centrale; a ogni fotogramma, se il rettangolo cambia, si sposta la finestra figlia (`SetWindowPos`, in pixel fisici = punti × scala).
- **Dipendenze**: solo il crate `windows` (MIT/Apache-2.0). Circa 350 righe, `unsafe` confinato in `rdp.rs`.

## Cosa è stato verificato

| Punto | Esito | Come |
|---|---|---|
| Creazione del controllo nella finestra egui | ✅ | versione letta dal controllo: 10.0.26100 |
| Convivenza con il disegno di egui (OpenGL) | ✅ | barra di egui sopra, controllo sotto, nessuna sovrapposizione (schermata) |
| Ridimensionamento con la finestra | ✅ | finestra portata da 1116×799 a 760×460: il controllo segue |
| Impostazione delle proprietà e `Connect` | ✅ | nessun errore; evento `OnConnecting` ricevuto |
| Eventi | ✅ | `OnConnecting`, `OnDisconnected`, `OnRemoteDesktopSizeChange`, `OnAuthenticationWarningDisplayed` ricevuti |
| Errori leggibili | ✅ | `GetErrorDescription` restituisce il testo in italiano (codice 1800 su 127.0.0.1: «È già in corso una sessione di console») |
| Arrivo fino all'autenticazione | ✅ | verso 127.0.0.2 il controllo si collega alla porta 3389 e apre la richiesta di credenziali |
| Memoria | ✅ | ~100–110 MB in debug con il controllo caricato (finestra vuota: 87 MB in release) |

## Prova a mano con una sessione vera (2026-12-07)

Verso un PC Windows 11 in rete locale:

1. **Immagine del desktop remoto** dentro la finestra ✅ — `OnConnected`, `OnLoginComplete`, desktop visibile nell'area sotto la barra di egui (schermata). Circa 340 MB in debug a sessione aperta.
2. **Credenziali** ✅ — senza nulla nei campi il controllo usa quelle salvate in Windows per l'host. La password scritta nel campo (`ClearTextPassword`): Giulio riferisce che funziona; da ricontrollare nella issue #8 con un host senza credenziali salvate.
3. **Tastiera e fuoco** ✅ (riferito da Giulio: «funziona tutto»).
4. **Nascondi/mostra** a sessione aperta ✅ (riferito da Giulio).
5. **Chiusura** della finestra a sessione aperta ✅ (riferito da Giulio).

Un primo tentativo era fallito con il codice 516 («computer remoto non raggiungibile»): problema di rete in quel momento, non dello spike; pochi minuti dopo la stessa connessione è riuscita.

Come riprovare:

```powershell
cargo run --manifest-path D:\HostCon\spikes\rdp-embedded\Cargo.toml -- <host> <utente>
```

Poi scrivere la password nel campo e premere «Connetti».

## Cose notate, da sistemare nella versione vera (issue #8)

- **Finestre di dialogo del controllo** (credenziali, avviso sul certificato) sono finestre modali sue: vanno bene, ma conviene passare sempre le credenziali dal profilo per non farle comparire.
- **Risveglio di egui**: gli eventi arrivano mentre egui dorme. Nello spike si ridisegna due volte al secondo; nella versione vera l'oggetto che riceve gli eventi deve chiamare `request_repaint`, così a riposo non si consuma nulla.
- **Tasti acceleratori** del controllo (`TranslateAccelerator`): non gestiti, perché il ciclo dei messaggi è di winit. Da valutare solo se la prova 3 mostra problemi.
- **Testo degli errori**: `GetErrorDescription` va letto come stringa (nello spike è stampato in forma grezza).
- **Dimensione del desktop remoto**: nello spike è fissata alla connessione con `SmartSizing` (l'immagine si adatta in scala). Il ridimensionamento vero della sessione (`UpdateSessionDisplaySettings`) è da aggiungere.
- **Evento 27** non mappato (probabilmente lo stato della connessione di rete): innocuo.

Nella issue #8: risveglio con `request_repaint` dall'oggetto degli eventi, testo degli errori letto come stringa, ridimensionamento vero con `UpdateSessionDisplaySettings`, credenziali del profilo passate al controllo. Acceleratori ancora non gestiti. Vedi ADR-0002 in `DECISIONS.md`.

## Decisione

Si resta su **Rust** (ADR-0001) e sulla strada del controllo ActiveX (ADR-0002): confermata. Il marcatore di ipotesi su RDP è stato tolto da `docs/analisi.md` e da ADR-0002. La versione vera si costruisce nella issue #8, ripartendo da `spikes/rdp-embedded/src/rdp.rs`.
