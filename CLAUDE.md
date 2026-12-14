# CLAUDE.md — HostCon

HostCon è un'app per Windows e macOS che aggrega le connessioni a host remoti (RDP, SSH e altri) con un'interfaccia minimale. Prende spunto da mRemoteNG. È scritta in Rust con `eframe`/egui. Prima di toccare il codice leggi `docs/analisi.md` (scelte, architettura, roadmap) e `DECISIONS.md`.

Repository: `GiulioMorandin96/HostCon` (pubblico, licenza MIT, ADR-0014; regole per chi contribuisce in `CONTRIBUTING.md`). Cartella di lavoro: `D:\HostCon`.

## Regole fondamentali

- **Minimale prima di tutto.** Ogni schermata mostra il minimo che serve; il resto sta in «Avanzate», richiuso. Prima di aggiungere un campo, un pulsante o un'impostazione chiediti se si può farne a meno. Non copiare la densità di mRemoteNG.
- **Leggera.** Un solo `.exe`, nessun runtime da installare, avvio immediato, niente lavoro a riposo (nessun ridisegno continuo, nessun polling stretto). Una dipendenza nuova va giustificata nella PR: cosa dà, quanto pesa.
- **Nessun segreto su file.** Password, chiavi e token stanno solo nell'archivio credenziali di Windows o, su Mac, nel Portachiavi. Mai in `connections.toml`, `settings.toml`, log, messaggi di errore, righe di comando visibili, test, Issue o PR. I file `.rdp` temporanei non contengono password e si cancellano dopo l'uso.
- **Motori di sistema, non riscritture.** RDP usa il motore Microsoft (`mstsc.exe` o il controllo ActiveX; su Mac «Windows App»), SSH usa l'OpenSSH di sistema. Non scrivere un client di protocollo da zero senza un ADR che lo decida.
- **La via di riserva resta.** «Apri in finestra esterna» (`mstsc`, terminale esterno) deve funzionare sempre, anche quando esiste la versione incorporata.
- **Licenze.** Ammesse: MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0 (non modificata), Unicode, BSL-1.0, e per i font OFL-1.1 e Ubuntu Font. L'elenco che fa testo è `deny.toml`. Vietate: GPL, AGPL, LGPL collegata staticamente. Se cambiano le dipendenze, `cargo deny check` deve passare.
- **[DA VERIFICARE]** nei documenti significa: ipotesi da confermare con una prova. Scrivi codice che renda facile cambiare quel dettaglio; quando la prova conferma o smentisce, aggiorna il documento e togli il marcatore.
- Non rimuovere funzionalità o documentazione esistente senza chiedere.

## Convenzioni

- Rust stable, edizione 2024. `cargo fmt` e `cargo clippy -D warnings` puliti prima di ogni commit.
- Piattaforme: Windows 10/11 a 64 bit e macOS 13+ su Apple Silicon (ADR-0009). Niente codice o astrazioni per altri sistemi. Il codice di un solo sistema sta dietro `#[cfg(windows)]` / `#[cfg(target_os = "macos")]`. Prima della PR, oltre ai controlli qui sotto, servono anche `cargo check --all-targets --target aarch64-apple-darwin` e `cargo clippy --all-targets --target aarch64-apple-darwin -- -D warnings`; i test per Mac li esegue la CI, solo nelle PR con l'etichetta `macos` (ADR-0012).
- `model` e `store` non dipendono da egui né dalle API di Windows e hanno test unitari. Il codice `unsafe` e COM sta solo nei moduli che lo dichiarano (`secrets`, `askpass`, `file_dialog`, `session/rdp_embedded` e `session/terminal`), con un commento `// SAFETY:` per ogni blocco.
- Errori con `thiserror` nei moduli, `anyhow` solo in `main`. Niente `unwrap()`/`expect()` fuori dai test, salvo invarianti spiegate in un commento.
- Niente runtime asincrono finché un ADR non lo introduce: lavori lunghi su thread, con canali verso l'interfaccia. L'interfaccia non si blocca mai su rete o disco.
- Nomi, commenti e commit in inglese. Testi mostrati all'utente e documentazione in italiano. I testi dell'interfaccia stanno in un solo modulo, non sparsi nel codice.
- Ogni modulo nuovo ha in testa un commento di poche righe: cosa fa e cosa non fa.
- Il formato di `connections.toml` ha un numero di versione; se cambia, si scrive la migrazione e un test con un file della versione precedente.

## Flusso di lavoro: Issue → ramo → PR → merge

Lineare, sempre, anche per le cose piccole. Su `main` non si fa mai push diretto.

1. **Issue.** Ogni lavoro parte da una Issue (`gh issue list`; se manca, `gh issue create`), in italiano: cosa si vuole, perché, quando è finita. Una Issue = una funzione o una correzione. Si lavora nell'ordine della roadmap, salvo indicazione diversa di Giulio.
2. **Ramo.** Parte da `origin/main` appena scaricato e si chiama `giulio/<numero>-<funzione>`, per esempio `giulio/5-rdp-esterno`. Uno per Issue.
3. **Commit.** Piccoli, in inglese, con la riga `Co-Authored-By` di Claude.
4. **Controlli prima della PR**, gli stessi della CI:
   - `cargo fmt --all --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test`
   - `cargo deny check`, se cambiano le dipendenze
   - se cambia l'interfaccia o una sessione: avvia l'app e prova davvero la funzione; nella PR scrivi cosa hai provato e cosa non hai potuto provare (per esempio un host che non c'è).
5. **PR.** `gh pr create --base main`. Titolo in inglese; descrizione in italiano: cosa cambia, perché, come è stato provato, `Closes #<issue>`. Una schermata se cambia l'interfaccia. Aggiorna `CHANGELOG.md` nella stessa PR.
6. **Merge.** Con i controlli verdi, **squash and merge** e ramo cancellato (`gh pr merge --squash --delete-branch`). Claude unisce solo quando Giulio lo ha chiesto in quella sessione; altrimenti lascia la PR aperta e lo dice. Mai unire con i controlli rossi.
7. **Dopo il merge.** Torna su `main`, `git pull`, e solo allora comincia la Issue successiva: una PR aperta alla volta.

Inoltre:

- Mai `git push --force` su `main`. Su un ramo già pubblicato niente rebase: se `main` va avanti, `git merge origin/main` nel ramo.
- Una scelta di architettura (nuova dipendenza importante, cambio di strada su RDP/SSH, formato dei dati) si scrive in `DECISIONS.md` come ADR breve, nella stessa PR che la applica. Se una scelta già presa sembra sbagliata, scrivi il dubbio e chiedi prima di cambiare rotta.
- Quello che scopri strada facendo e non riguarda la Issue in corso diventa una Issue nuova, non un'aggiunta alla PR.
- La memoria di Claude non sostituisce il repository: ciò che serve la prossima volta va in `DECISIONS.md`, `docs/` o in questo file.

## Minuti di GitHub Actions

Le regole dell'ADR-0012 sono nate quando il repository era privato e i minuti contati (Windows 2, macOS 10, ogni job arrotondato al minuto). Da pubblico i runner standard sono gratuiti (ADR-0014), ma le regole restano finché Giulio non le rivede: se ne consumano il meno possibile.

- I controlli si fanno prima in locale: la CI conferma, non è il banco di prova. Un push per PR quando si può; le correzioni si raggruppano in un push solo. Niente `gh run rerun` senza un motivo.
- L'etichetta `macos` si mette aprendo la PR (`gh pr create --label macos`) solo se tocca codice `#[cfg(target_os = "macos")]`, il codice comune da cui dipende, le dipendenze, oppure è una PR di rilascio. Senza etichetta il job macOS non parte.
- Una PR di sola documentazione (`.md`, `docs/`) non avvia la CI: si unisce senza controlli.
- Una PR che tocca `packaging/**` o `release.yml` avvia anche il workflow Release (circa 48 minuti): solo quando serve davvero.
- Rilasci raggruppati: non un tag per ogni PR, salvo richiesta di Giulio.
- Prima di aggiungere un job, una matrice o un workflow pianificato si stima quanti minuti costa e lo si scrive nella PR.

## Cosa NON fare

- Non salvare o scrivere password in chiaro da nessuna parte, nemmeno «temporaneamente».
- Non aggiungere proprietà di connessione «perché mRemoteNG le ha»: si aggiungono quando servono a un caso reale.
- Non introdurre WebView, Electron/Tauri o un runtime .NET.
- Non disattivare i controlli del certificato RDP o della chiave host SSH di nascosto: se l'utente li allenta, lo sceglie lui, per quell'host, e si vede.
- Non provare connessioni verso host reali di Giulio o dei suoi clienti senza che lo chieda lui.

## Note personali

- Riassunto su Obsidian (richiesta di Giulio, 2026-12-06): in ogni sessione, quando un lavoro è finito ed è andato a buon fine, alla fine scrivi un riassunto con le parti importanti (cosa si è fatto, dove sta, decisioni, problemi incontrati e come si sono risolti, cosa resta da fare) e salvalo nel vault Obsidian con la skill `obsidian-note`. Senza chiedere conferma; una nota per lavoro, aggiornando quella esistente se il lavoro continua.
