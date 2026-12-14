# Contribuire a HostCon

Grazie dell'interesse. HostCon è un'app piccola e vuole restarlo: prima di scrivere codice conviene parlarne in una Issue. Le regole complete stanno in [CLAUDE.md](CLAUDE.md), le scelte di fondo in [docs/analisi.md](docs/analisi.md) e [DECISIONS.md](DECISIONS.md); qui c'è l'essenziale.

## Prima di tutto, una Issue

- **Un errore:** apri una Issue con il modello «Errore». Scrivi versione di HostCon, sistema (Windows o Mac), cosa hai fatto, cosa ti aspettavi e cosa è successo.
- **Una funzione nuova:** apri una Issue con il modello «Proposta» e aspetta una risposta prima di lavorarci. HostCon è minimale per scelta: una proprietà o un pulsante si aggiungono quando servono a un caso reale, non perché mRemoteNG li ha.
- **Una falla di sicurezza:** non aprire una Issue pubblica. Usa «Security» › «Report a vulnerability» nella pagina del repository: la segnalazione resta privata finché non c'è una correzione.

Una Issue = una funzione o una correzione.

## Mai segreti

Nelle Issue, nelle PR, nei log, nelle schermate e nei test non vanno password, chiavi, token, né nomi o indirizzi dei tuoi host reali. Per gli esempi usa `*.lab.test`, `example.test`, `10.0.0.x` o `192.0.2.x`. Nell'app le password stanno solo nell'archivio credenziali di Windows o nel Portachiavi del Mac, mai su file.

## Ramo e commit

- Fai un fork e crea un ramo da `main` aggiornato, uno per Issue: `<tuo-utente>/<numero>-<funzione>`, per esempio `mario/123-tasto-copia`.
- Commit piccoli, con il messaggio in inglese.
- Codice, nomi e commenti in inglese; testi mostrati all'utente e documentazione in italiano. I testi dell'interfaccia stanno in un solo modulo.

## Controlli in locale

Prima di aprire la PR, sul tuo computer:

```powershell
cargo fmt --all --check
```

```powershell
cargo clippy --all-targets -- -D warnings
```

```powershell
cargo test
```

Se cambi le dipendenze, anche `cargo deny check`: sono ammesse solo le licenze elencate in `deny.toml` (niente GPL, AGPL, LGPL collegata staticamente). Una dipendenza nuova va giustificata nella PR: cosa dà e quanto pesa.

Se tocchi codice per il Mac (`#[cfg(target_os = "macos")]`), anche:

```powershell
cargo clippy --all-targets --target aarch64-apple-darwin -- -D warnings
```

Se cambi l'interfaccia o una sessione, avvia l'app e prova davvero la funzione, con host di prova.

## La pull request

- Verso `main`, con il modello già pronto: cosa cambia, perché, come l'hai provato, cosa non hai potuto provare, `Closes #<numero>`.
- Titolo in inglese, descrizione in italiano. Una schermata se cambia l'interfaccia.
- Aggiungi una riga in `CHANGELOG.md`, sotto «Non ancora rilasciato», scritta per chi usa l'app.
- La CI parte dopo che il manutentore l'ha approvata (vale per tutte le PR da fork). Quando puoi, raggruppa in un push solo le correzioni chieste nella revisione.
- Su `main` si entra solo da PR, con i controlli verdi e la revisione del manutentore. Il merge è sempre «squash and merge».

## Licenza

Contribuendo accetti che il tuo codice sia distribuito con la stessa licenza di HostCon, quella del file [LICENSE](LICENSE).
