# Spike: terminale incorporato (issue #9)

Data: 2026-12-07. Codice: `spikes/ssh-terminal/` (da buttare: serve solo a rispondere alla domanda).

## Domanda

Si può eseguire `ssh.exe` di Windows in uno pseudo-terminale (ConPTY) e disegnarlo in egui, con resa, tastiera e prestazioni da terminale vero, senza ridisegnare a riposo?

## Risposta in breve

**[In corso]** Processo, analisi delle sequenze, colori, ridimensionamento, output lunghi e riposo: verificati senza finestra. Resa a schermo, tastiera (AltGr, Ctrl+C), copia e incolla e scorrimento: da provare a mano.

## Come è fatto

- **Pseudo-terminale e analisi**: `alacritty_terminal` 0.26 (Apache-2.0). Apre il programma in ConPTY (`tty::new`), ha già il thread che legge l'uscita e aggiorna la griglia (`EventLoop`), la cronologia e la selezione. Niente ConPTY scritto a mano.
- **`egui_term` scartato**: è ferma alla 0.1 per egui 0.31 (noi usiamo la 0.38) e non è aggiornata da aprile 2025. Il disegno è nostro: circa 450 righe in tutto.
- **Disegno**: una cella alla volta nella sua colonna (così i caratteri larghi non spostano la riga), sfondo solo dove non è quello normale, cursore a blocco (vuoto se il terminale non ha il fuoco). Font monospazio di egui.
- **Colori**: i 16 colori Campbell di Windows Terminal, cubo 256 colori, scala di grigi, colori veri (24 bit), più quelli cambiati dal programma.
- **Tastiera**: i caratteri arrivano come testo da egui e vanno al terminale così come sono, quindi AltGr (che Windows segnala come Ctrl+Alt) non si confonde con le combinazioni Ctrl. Frecce, Home/Fine, Pag, F1–F12, Ins/Canc con le sequenze xterm, comprese le varianti con Maiusc/Alt/Ctrl e la modalità «application cursor». Ctrl+lettera manda il carattere di controllo. Tab, frecce ed Esc restano al terminale (blocco del fuoco di egui).
- **Copia e incolla**: selezione col mouse; Ctrl+C copia se c'è una selezione, altrimenti interrompe (come Windows Terminal); Ctrl+V incolla, con il «bracketed paste» se il programma lo chiede.
- **Scorrimento all'indietro**: rotellina e Maiusc+Pag su/giù, 10 000 righe; scrivere riporta in fondo.
- **Riposo**: l'interfaccia si ridisegna solo quando il thread del terminale segnala novità (`request_repaint`).

## Cosa è stato verificato

Con una modalità di prova senza finestra (`--check`): avvia il programma in ConPTY, aspetta che finisca e stampa lo schermo come lo vede il terminale.

| Punto | Esito | Come |
|---|---|---|
| Programma in ConPTY, uscita e codice di uscita | ✅ | `cmd /c …`: testo letto, «exit code: 0» |
| Testo UTF-8 | ✅ | `echo ciao àèìòù €` mostrato giusto |
| Colori | ✅ | `Write-Host rosso -ForegroundColor Red`: 5 celle colorate |
| Dimensione vista dal programma | ✅ | PowerShell legge 80×24 |
| SSH di sistema | ✅ | `ssh -- prova.invalid`: l'errore «Could not resolve hostname» si vede, codice 255 (3 prove su 3) |
| Output lunghi | ✅ | `dir /s C:\Windows\System32\drivers`: 784 righe in 0,11 s (release) |
| Riposo | ✅ | finestra aperta: CPU ferma per 5 s, nessun fotogramma; 90 MB di memoria |
| Ultime righe di un programma che esce subito | ⚠️ | `cmd /c "echo uno & ver & echo fine"`: dopo «uno» il resto si perde. Vedi sotto |

Poi con la finestra vera, premendo tasti veri (SendKeys di Windows, tastiera italiana: AltGr passa come Ctrl+Alt come da una tastiera fisica) e fotografando la finestra:

| Punto | Esito | Come |
|---|---|---|
| Resa del testo | ✅ | font monospazio nitido, cursore a blocco |
| Accentate | ✅ | `àèìòù` |
| **AltGr** (`€ @ # [ ] { }`) | ✅ dopo correzione | prima mancavano tutti: egui scarta il testo quando è premuto Ctrl, e Windows segnala AltGr come Ctrl+Alt. Corretto chiedendo a Windows il carattere del tasto fisico con AltGr (`ToUnicodeEx`), con la tastiera attiva |
| Ctrl+C | ✅ | interrompe `ping -t` |
| Freccia su, Tab, Esc | ✅ | cronologia di `cmd`, completamento `cd s` → `cd src` |
| Colori | ✅ | 16 colori, 256, 24 bit, sottolineato, corsivo, inverso |
| Grassetto | ❌ | non si vede (manca il font grassetto) |
| Ideogrammi, emoji | ❌ | quadratini: il font di egui non li ha |
| Programma a tutto schermo | ✅ | `edit` di Windows: menu, barra di stato, frecce |
| Ridimensionamento | ✅ | da 106×32 a 74×21 con `edit` aperto: si ridisegna alla nuova misura |
| Cursore sopra un carattere | ⚠️ | il blocco copre il carattere: va disegnato in negativo |
| **Ctrl+Q** | ✅ dopo correzione | chiudeva lo spike: egui ha Ctrl+Q come «esci» (e Ctrl +/− per lo zoom). Tolti nello spike; in HostCon è la Issue #23 |
| Riposo | ✅ | a terminale fermo il contatore dei fotogrammi non sale; ultimo fotogramma 0,2–0,6 ms |

## Da provare a mano

Avvio: dalla cartella `spikes/ssh-terminal`, `cargo run --release` (apre `cmd.exe`) oppure `cargo run --release -- ssh -- <host>`.

1. **Resa**: testo nitido, colori (`dir`, `powershell`, `ls --color` su un host Linux), cursore, programmi a schermo pieno (`htop`, `vim`, `nano`, `mc`).
2. **Ridimensionamento**: allargare e stringere la finestra; `htop` o `vim` devono ridisegnarsi alla nuova misura.
3. **Tastiera italiana**: `@ # [ ] { }` con AltGr, accentate, Ctrl+C che interrompe (`ping -t`), frecce nella cronologia della shell, Tab per completare, Esc in `vim`, F-tasti in `mc`.
4. **Copia e incolla**: selezionare col mouse e Ctrl+C, poi Ctrl+V; incollare più righe.
5. **Scorrimento**: rotellina e Maiusc+Pag su/giù dopo un output lungo; scrivere torna in fondo.
6. **Prestazioni**: `cat` di un file grande o `find /` sull'host; la barra in basso mostra la durata dell'ultimo fotogramma.
7. **Riposo**: a terminale fermo il contatore «frame» nella barra in basso non deve salire.

## Problemi trovati

- **Ultime righe perse all'uscita.** Quando il processo esce, `alacritty_terminal` legge l'uscita una volta sola, ma ConPTY può non averla ancora consegnata. Per SSH l'errore di connessione si è visto in tutte le prove, ma il rischio resta per i messaggi finali. Rimedio per la #10: un ciclo di lettura nostro che, all'uscita del processo, chiude lo pseudo-terminale e legge fino alla fine del flusso; in ogni caso la scheda resta aperta e mostra il codice di uscita.
- **Grassetto**: il font monospazio di egui non ha la variante grassetto; per ora il grassetto non si vede. Da decidere nella #10 (font grassetto incluso, oppure colore più chiaro).
- **Caratteri larghi** (CJK, emoji): occupano due celle ma il disegno del glifo può non coincidere; da valutare solo se serve.

## Dipendenze

`alacritty_terminal` porta con sé `vte`, `polling`, `miow`, `piper`, `parking_lot`, `regex-automata` e una seconda versione di `windows-sys` (0.59). Licenze MIT/Apache-2.0; `cargo deny check` va fatto nella #10, quando entra nell'app.

## Decisione

**[In corso]**: si scrive dopo le prove a mano.
