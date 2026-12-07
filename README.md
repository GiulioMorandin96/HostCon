# HostCon

Aggregatore di connessioni a host remoti per Windows: RDP, SSH e altri, in un'unica finestra minimale. Prende spunto da mRemoteNG, con meno cose in vista, avvio immediato e password custodite dall'archivio credenziali di Windows.

Stato: **prima versione, 0.1.0**. Roadmap e scelte in [docs/analisi.md](docs/analisi.md), decisioni in [DECISIONS.md](DECISIONS.md), regole di lavoro in [CLAUDE.md](CLAUDE.md).

## Installare

Dalla pagina dei rilasci su GitHub: `HostCon-<versione>-Setup.exe` (per il proprio utente, senza amministratore; lanciato di nuovo aggiorna) oppure `HostCon-<versione>-portabile.zip` (il solo `hostcon.exe`, da mettere dove si vuole). Connessioni e impostazioni stanno in `%APPDATA%\HostCon`, le password nell'archivio credenziali di Windows. L'installer non è firmato: al primo avvio Windows può dire «Windows ha protetto il PC»; si prosegue con «Ulteriori informazioni» › «Esegui comunque».

## Rilasciare una versione

1. In `Cargo.toml` la nuova versione; in `CHANGELOG.md` la sezione `## <versione> — <data>` con le righe di «Non ancora rilasciato».
2. PR e merge come sempre.
3. Su `main` aggiornato: `git tag v<versione>` e `git push origin v<versione>`. La CI (`release.yml`) costruisce installer e zip, prova installazione e disinstallazione e pubblica il rilascio con la sezione del changelog.

L'installer si può costruire anche in locale, con [NSIS](https://nsis.sourceforge.io) 3.13:

```powershell
makensis /DVERSION=0.1.0 /DEXE=D:\HostCon\target\release\hostcon.exe /DOUT=D:\HostCon\dist packaging\windows\hostcon.nsi
```

## Compilare e avviare

Serve Rust stable (`rustup`) su Windows 10/11 a 64 bit.

```powershell
cargo run
```

```powershell
cargo build --release
```

L'eseguibile esce in `target\release\hostcon.exe`.

## Controlli

```powershell
cargo fmt --all --check
```

```powershell
cargo clippy --all-targets -- -D warnings
```

```powershell
cargo test
```

## Come si lavora

Issue → ramo `giulio/<numero>-<funzione>` → pull request → squash and merge. Mai push diretto su `main`.
