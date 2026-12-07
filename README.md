# HostCon

Aggregatore di connessioni a host remoti per Windows: RDP, SSH e altri, in un'unica finestra minimale. Prende spunto da mRemoteNG, con meno cose in vista, avvio immediato e password custodite dall'archivio credenziali di Windows.

Stato: **in costruzione** (tappa M0). Roadmap e scelte in [docs/analisi.md](docs/analisi.md), decisioni in [DECISIONS.md](DECISIONS.md), regole di lavoro in [CLAUDE.md](CLAUDE.md).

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
