# BJMPC Mail

Client de messagerie de bureau (Windows et Linux) au design Fluent, par BJMPC Informatique.

**Le principe :** quel que soit le protocole du compte (IMAP, POP3, Outlook.fr via Microsoft Graph, Gmail), chaque message et chaque pièce jointe est copié sur le PC au format standard **.eml**, avec un index de recherche **SQLite**. L'archive reste lisible sans BJMPC Mail (Thunderbird, Outlook, un éditeur de texte), et un message supprimé du serveur reste dans l'archive.

## Fonctions

| | |
|---|---|
| **Comptes** | IMAP/SMTP, POP3/SMTP (mot de passe), Outlook.fr / Hotmail / Microsoft 365 (Microsoft Graph, OAuth2), Gmail (IMAP/SMTP XOAUTH2, OAuth2) |
| **Archive locale** | un `.eml` par message, rangé par compte / dossier / mois ; index SQLite FTS5 ; rien n'est jamais effacé du disque par une suppression côté serveur |
| **Lecture** | boîte unifiée, non lus, dossiers par compte, filtre pièces jointes, recherche plein texte hors ligne (sans accents, par début de mot) |
| **HTML** | affiché dans un cadre isolé sans script ; images distantes (pisteurs) bloquées par défaut, affichables à la demande ; liens ouverts dans le navigateur |
| **Écriture** | nouveau, répondre, répondre à tous, transférer (pièces jointes d'origine reprises), Cc/Cci, pièces jointes, signature par compte, autocomplétion des adresses, brouillons enregistrés localement en continu |
| **Envoi** | copie immédiate dans « Envoyés » de l'archive ; en IMAP classique, copie déposée aussi dans « Envoyés » sur le serveur |
| **Actions** | lu / non lu et suppression répercutés sur le serveur (corbeille du serveur) ; corbeille locale avec restauration |
| **Gmail** | agenda Google (−7 jours / +4 mois) et contacts Google copiés en local, consultables hors ligne |
| **Synchronisation** | automatique (5, 15, 30, 60 min ou manuelle), plus récents d'abord, reprise après coupure |
| **Sécurité** | mots de passe et jetons dans le coffre du système (Gestionnaire d'identification Windows / Secret Service sous Linux), jamais dans un fichier ; TLS obligatoire (SSL/TLS ou STARTTLS) |
| **Interface** | Fluent 2, thème clair / sombre / système, couleur d'accent, raccourcis clavier |

Raccourcis : `N` nouveau message · `R` répondre · `Maj+R` répondre à tous · `Suppr` supprimer · `↑ ↓` message précédent / suivant · `F5` synchroniser · `Échap` fermer.

## Installer

### Le plus simple : laisser GitHub fabriquer les installateurs

1. Poussez ce dossier dans un dépôt GitHub.
2. Onglet **Actions** › **Compiler BJMPC Mail** › **Run workflow**.
3. Au bout de 15 à 20 minutes, téléchargez les **artefacts** :
   - `bjmpc-mail-windows-latest` : `BJMPC Mail_0.1.0_x64-setup.exe` (recommandé) et `.msi`
   - `bjmpc-mail-ubuntu-22.04` : `.deb` (Debian 13, Ubuntu), `.rpm` (Fedora) et `.AppImage`

Pour une version publiée : `git tag v0.1.0 && git push --tags` crée un brouillon de *Release* avec tous les installateurs.

### Signature « BJMPC Informatique »

Les installateurs Windows sont signés avec le certificat **BJMPC Informatique** dès que le secret `BJMPC_CERT_PFX` existe dans le dépôt (*Settings › Secrets and variables › Actions*). Ce certificat est auto-signé : chez le client, lancez une fois `certificat/Installer-certificat-BJMPC.cmd` (fourni avec les installateurs) pour que Windows le reconnaisse — l'installateur affiche alors « Éditeur vérifié : BJMPC Informatique » et n'est plus bloqué par SmartScreen. Détails : `certificat/LISEZMOI-certificat.txt`.

Sans le certificat installé, SmartScreen affiche « Windows a protégé votre ordinateur » › **Informations complémentaires** › **Exécuter quand même**.

### Compiler sur son PC

**Windows :** [Rust](https://rustup.rs), [Node.js LTS](https://nodejs.org), et les « Outils de génération Visual Studio » (charge de travail *Développement Desktop en C++*). WebView2 est déjà présent sur Windows 10/11.

**Debian 13 / Ubuntu :**
```bash
sudo apt install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libdbus-1-dev build-essential
```
**Fedora :**
```bash
sudo dnf install webkit2gtk4.1-devel openssl-devel librsvg2-devel libappindicator-gtk3-devel dbus-devel
sudo dnf group install c-development
```

Puis, dans le dossier du projet :
```bash
npm install
npm run dev      # lancer en mode développement
npm run build    # installateurs dans target/release/bundle/
```

Sous Linux, les mots de passe vont dans **KWallet** (KDE) ou **GNOME Keyring** : le service « Secret Service » doit être actif (c'est le cas par défaut sur KDE Plasma 6 et GNOME).

## Comptes Outlook.fr et Gmail : enregistrer son application (une seule fois)

Microsoft et Google n'acceptent plus les mots de passe classiques pour la messagerie : chaque logiciel doit être enregistré chez eux. C'est gratuit et prend 5 minutes. Les identifiants obtenus se collent ensuite dans **Paramètres › Applications OAuth**.

### Microsoft (Outlook.fr, Hotmail, Live, Microsoft 365)

1. Ouvrez <https://entra.microsoft.com> avec votre compte Microsoft › **Applications** › **Inscriptions d'applications** › **Nouvelle inscription**.
2. Nom : `BJMPC Mail`. Types de comptes : **Comptes dans un annuaire organisationnel et comptes Microsoft personnels**.
3. URI de redirection : plateforme **Client public/natif (mobile et bureau)**, valeur `http://localhost` (le port est libre, BJMPC Mail en choisit un à chaque connexion).
4. **Authentification** › *Paramètres avancés* › **Autoriser les flux de clients publics** : **Oui**.
5. **Autorisations d'API** › Microsoft Graph › *Autorisations déléguées* : `Mail.ReadWrite`, `Mail.Send`, `User.Read`, `offline_access`.
6. Copiez l'**ID d'application (client)** (page *Vue d'ensemble*) dans BJMPC Mail.

Aucun secret client n'est nécessaire : BJMPC Mail utilise PKCE.

### Google (Gmail, agenda, contacts)

1. Ouvrez <https://console.cloud.google.com> › créez un projet `BJMPC Mail`.
2. **API et services › Bibliothèque** : activez **Google Calendar API** et **People API** (le courrier passe par IMAP, aucune API Gmail à activer).
3. **Écran de consentement OAuth** : type **Externe**, nom `BJMPC Mail`, votre adresse en contact. Dans **Utilisateurs test**, ajoutez votre (vos) adresse(s) Gmail.
4. **Identifiants › Créer des identifiants › ID client OAuth** › type **Application de bureau**.
5. Copiez l'**ID client** et le **code secret du client** dans BJMPC Mail (pour une appli de bureau, ce « secret » n'est pas confidentiel ; Google l'exige quand même).

> En mode « Test », Google fait expirer la connexion au bout de 7 jours (il faut alors cliquer sur **Reconnecter** dans Paramètres). Pour éviter cela, passez l'application en **Production** sur l'écran de consentement : pour un usage personnel non vérifié, Google affiche un avertissement « application non validée » à la connexion, qu'on peut passer via *Paramètres avancés*.

## Où sont mes données ?

| | Windows | Linux |
|---|---|---|
| Archive (par défaut, modifiable dans Paramètres) | `Documents\BJMPC Mail\` | `~/.local/share/bjmpc-mail/` |
| Configuration (comptes, réglages, sans mot de passe) | `%APPDATA%\bjmpc-mail\config.json` | `~/.config/bjmpc-mail/config.json` |
| Mots de passe et jetons | Gestionnaire d'identification Windows (« bjmpc-mail ») | KWallet / GNOME Keyring |

```
BJMPC Mail/
├── index.sqlite                     ← index (reconstructible à partir des .eml)
└── comptes/
    └── contact@alliancehumaine.org/
        ├── Boîte de réception/2026-11/20261119-084200_339935876d20.eml
        └── Envoyés/2026-11/…
```

La variable d'environnement `BJMPC_MAIL_CONFIG` permet d'utiliser un autre fichier de configuration (installation portable, tests).

Sauvegarder l'archive = copier ce dossier (sur le NAS, pCloud…).

## Architecture

```
core/        moteur Rust, sans interface (testable seul)
  store.rs       archive .eml + index SQLite FTS5
  imap_sync.rs   IMAP : synchro de tous les dossiers, drapeaux, suppression, Envoyés
  pop3.rs        client POP3 (TLS / STLS) et relève
  smtp.rs        envoi (mot de passe ou XOAUTH2)
  graph.rs       Microsoft Graph : requêtes delta, MIME brut, envoi MIME
  google.rs      Gmail (IMAP/SMTP), agenda et contacts Google
  oauth.rs       OAuth2 bureau : PKCE + retour sur http://localhost:<port>
  engine.rs      point d'entrée utilisé par l'interface
src-tauri/   application Tauri 2 : commandes et synchronisation en arrière-plan
ui/          interface Fluent (HTML/CSS/JS natif, sans framework)
```

## Tests

```bash
cargo test -p bjmpc-mail-core
```

Test de bout en bout contre de vrais serveurs (Dovecot IMAP/POP3 + SMTP locaux, voir l'en-tête de `core/tests/live_servers.rs`) :
```bash
BJMPC_LIVE_TEST=1 cargo test -p bjmpc-mail-core --test live_servers -- --nocapture
```
Il vérifie : ajout de compte IMAP (TLS et STARTTLS) et POP3, synchronisation, noms de dossiers accentués, recherche, pièces jointes, lu/non lu sur le serveur, suppression vers la corbeille, conservation locale d'un message effacé du serveur, envoi SMTP avec Cci invisible, copie dans Envoyés sans doublon, mot de passe refusé.

## Limites de cette version 0.1

- Rédaction en texte brut (pas encore d'éditeur riche HTML).
- Outlook.fr : courrier uniquement (agenda et contacts Outlook pas encore synchronisés).
- Synchronisation périodique (pas encore de « push » IMAP IDLE).
- Gmail : un message portant plusieurs libellés est copié dans chacun de ces dossiers.
- Pas encore de chiffrement de l'archive, de sauvegarde automatique, ni de S/MIME / PGP.
- Les connexions Microsoft Graph et Google ont été écrites selon leur documentation mais n'ont pas pu être testées sans identifiants réels : à valider à la première connexion.
