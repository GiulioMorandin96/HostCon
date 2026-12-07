# Changelog

Le novità di HostCon, dalla più recente. Una riga per PR, scritta per chi usa l'app.

## Non ancora rilasciato

- Importazione da mRemoteNG e da file `.rdp`: «Importa…» sotto le cartelle (o trascinando i file sulla finestra) mostra prima un'anteprima di cosa entrerà, poi aggiunge le connessioni. Da mRemoteNG arrivano cartelle, host RDP e SSH, porte, note, preferiti e utenti, in una nuova cartella «mRemoteNG»; le password, se il file usa la protezione di serie di mRemoteNG, diventano profili di credenziali nell'archivio di Windows. Gli altri protocolli e le password non leggibili si segnalano nell'anteprima (#11).
- Connessione SSH nella scheda: doppio clic (o «Connetti») su un host SSH apre un terminale dentro HostCon, in una scheda; più terminali insieme. Il terminale segue la dimensione della finestra, la rotellina scorre all'indietro, si seleziona col mouse e si copia con Ctrl+C (senza selezione Ctrl+C interrompe), Ctrl+V incolla. Tastiera italiana completa, AltGr compreso; con il terminale davanti Ctrl+Q e Ctrl+K vanno al programma. Se la connessione cade, la scheda mostra il messaggio di SSH e offre «Riconnetti»; con `exit` la scheda si chiude. «Apri in finestra esterna» (menu della connessione o barra della scheda) usa ancora Windows Terminal (#10).
- Copia e incolla usano gli appunti di Windows anche nei campi di testo (#24).
- Prova tecnica del terminale dentro una scheda (SSH e riga di comando): funziona, si costruisce nella prossima versione. Nessun cambiamento nell'app (#9).
- Connessione RDP nella scheda: doppio clic (o «Connetti») su un host RDP apre la sessione dentro HostCon, in una scheda; più sessioni in più schede. La sessione segue la dimensione della finestra, «Schermo intero» la stacca su tutto lo schermo, e se cade la scheda dice perché e offre «Riconnetti». «Apri in finestra esterna» (menu della connessione o barra della scheda) usa ancora Desktop remoto di Windows (#8).

- Nuova connessione senza profilo di credenziali: subito dopo «Salva» una piccola finestra chiede utente e password, li salva come profilo della connessione nell'archivio di Windows; «Non ora» la salta (#6).
- Connessione SSH: doppio clic (o «Connetti») su un host SSH apre `ssh` in una nuova scheda di Windows Terminal (o in una console, se manca). In «Avanzate»: utente SSH e chiave privata; senza utente vale quello del profilo, e la password del profilo arriva a SSH senza doverla digitare. Se il client SSH di Windows non c'è, la barra in basso dice come aggiungerlo (#6).
- Connessione RDP: doppio clic (o «Connetti») su un host RDP apre Desktop remoto di Windows in una finestra a parte, già con utente e password del profilo. In «Avanzate»: finestra o schermo intero, tutti gli schermi, appunti, gateway, e «Usa sempre il profilo» per togliere la password che Windows avesse già salvato per quell'host. Nessuna password su file: il file `.rdp` temporaneo non la contiene e si cancella alla chiusura (#5).
- Profili di credenziali («Credenziali», in basso a sinistra): nome, utente e password riusabili, salvati nell'archivio credenziali di Windows e mai su file. Una connessione sceglie un profilo oppure lo prende dalla cartella; eliminare un profilo dice prima quante connessioni lo usano (#4).
- Dashboard: all'avvio si vedono le connessioni salvate, a riquadri; a sinistra «Tutte», «Preferiti» e le cartelle. Si creano, modificano, duplicano, spostano ed eliminano connessioni e cartelle (tasto destro), si cerca con Ctrl+K e Invio apre il primo risultato. Il doppio clic apre una scheda, per ora segnaposto (#3).
- Le connessioni (cartelle, host, preferiti) hanno un formato e si salvano in `%APPDATA%\HostCon\connections.toml`, con copia di riserva; nessuna password nel file (#2).
- Scheletro dell'app: si apre la finestra «HostCon», ancora vuota (#1).
- Analisi iniziale, decisioni di partenza e regole di lavoro.
