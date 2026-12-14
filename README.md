# HostCon

Aggregatore di connessioni a host remoti per Windows e Mac: RDP, SSH e altri, in un'unica finestra minimale. Prende spunto da mRemoteNG, con meno cose in vista, avvio immediato e password custodite dall'archivio credenziali di Windows o dal Portachiavi del Mac.

Stato: **0.4.1**. Roadmap e scelte in [docs/analisi.md](docs/analisi.md), decisioni in [DECISIONS.md](DECISIONS.md), regole di lavoro in [CLAUDE.md](CLAUDE.md).

## Installare

Dalla [pagina dei rilasci](https://github.com/GiulioMorandin96/HostCon-releases/releases), pubblica: `HostCon-<versione>-Setup.exe` (per il proprio utente, senza amministratore; lanciato di nuovo aggiorna) oppure `HostCon-<versione>-portabile.zip` (il solo `hostcon.exe`, da mettere dove si vuole). Connessioni e impostazioni stanno in `%APPDATA%\HostCon`, le password nell'archivio credenziali di Windows. L'installer non è firmato: al primo avvio Windows può dire «Windows ha protetto il PC»; si prosegue con «Ulteriori informazioni» › «Esegui comunque».

**Mac** (Apple Silicon, macOS 13 o successivo): `HostCon-<versione>-macOS.dmg`. Si apre e si trascina HostCon in «Applicazioni». HostCon non è notarizzato da Apple, quindi la prima volta macOS non lo apre: si va in «Impostazioni di Sistema» › «Privacy e sicurezza» e, in fondo, si sceglie «Apri comunque» accanto a HostCon. In alternativa, da Terminale: `xattr -dr com.apple.quarantine /Applications/HostCon.app`. Connessioni e impostazioni stanno in `~/Library/Application Support/HostCon`, le password nel Portachiavi. Per RDP serve «Windows App» di Microsoft, gratis dal Mac App Store. Su Mac RDP si apre sempre in Windows App, non in una scheda (ADR-0009).

**Aggiornare** (dalla 0.3.0): «Impostazioni» › «Cerca aggiornamenti» e poi «Aggiorna e riavvia». HostCon scarica la nuova versione, ne controlla lo SHA-256, si chiude, la installa e si riapre; connessioni, impostazioni e profili restano. La versione portabile si aggiorna a mano. Fino alla 0.2.0 si aggiorna lanciando il nuovo installer, o su Mac trascinando di nuovo HostCon in «Applicazioni» (ADR-0011).

## Rilasciare una versione

1. In `Cargo.toml` la nuova versione; in `CHANGELOG.md` la sezione `## <versione> — <data>` con le righe di «Non ancora rilasciato».
2. PR e merge come sempre.
3. Su `main` aggiornato: `git tag v<versione>` e `git push origin v<versione>`. La CI (`release.yml`) costruisce installer e zip per Windows e la `.dmg` per Mac, prova installazione e disinstallazione e l'avvio dell'app dalla `.dmg`, e pubblica il rilascio con la sezione del changelog, qui e nel repository pubblico `HostCon-releases` (segreto `RELEASES_TOKEN`), da cui HostCon legge gli aggiornamenti. La `.dmg` si costruisce solo su un Mac: `packaging/macos/build-dmg.sh <versione> target/release/hostcon dist`.

L'installer si può costruire anche in locale, con [NSIS](https://nsis.sourceforge.io) 3.13:

```powershell
makensis /DVERSION=0.4.1 /DEXE=D:\HostCon\target\release\hostcon.exe /DOUT=D:\HostCon\dist packaging\windows\hostcon.nsi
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

Issue → ramo `giulio/<numero>-<funzione>` → pull request → squash and merge. Mai push diretto su `main`. Per contribuire: [CONTRIBUTING.md](CONTRIBUTING.md).

## Licenza

MIT, vedi [LICENSE](LICENSE).
