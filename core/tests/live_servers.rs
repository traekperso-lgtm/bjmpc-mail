//! Test de bout en bout contre de vrais serveurs IMAP/POP3/SMTP locaux.
//! Lancement : BJMPC_LIVE_TEST=1 cargo test --test live_servers -- --nocapture
//! (Dovecot sur 10993/10143/10995/10110, SMTP sur 10465/10587, utilisateur ben / secret123.)

use std::path::{Path, PathBuf};

use bjmpc_mail_core::secrets::MemoryStore;
use bjmpc_mail_core::*;

const MAILDIR: &str = "/tmp/mailtest/mail/ben/Maildir";

fn deliver(name: &str, raw: &str) {
    let dir = Path::new(MAILDIR).join("new");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{name}.test")), raw.replace('\n', "\r\n")).unwrap();
}

fn server_files(sub: &str) -> Vec<PathBuf> {
    let mut v = vec![];
    for d in ["cur", "new"] {
        if let Ok(rd) = std::fs::read_dir(Path::new(MAILDIR).join(sub).join(d)) {
            v.extend(rd.flatten().map(|e| e.path()));
        }
    }
    v
}

fn conf(port: u16, security: Security) -> ServerConf {
    ServerConf { host: "localhost".into(), port, security, allow_invalid_certs: true }
}

#[test]
fn imap_pop3_smtp_end_to_end() {
    if std::env::var("BJMPC_LIVE_TEST").is_err() {
        eprintln!("ignoré (BJMPC_LIVE_TEST non défini)");
        return;
    }
    let _ = std::fs::remove_dir_all("/tmp/mailtest/mail/ben");
    let _ = std::process::Command::new("chown").args(["-R", "vmail:vmail", "/tmp/mailtest/mail"]).status();
    let work = tempfile::tempdir().unwrap();
    let cfg_path = work.path().join("config.json");
    std::fs::write(
        &cfg_path,
        serde_json::json!({ "settings": { "archive_dir": work.path().join("archive") }, "accounts": [] }).to_string(),
    )
    .unwrap();
    let engine = Engine::open(&cfg_path, Box::new(MemoryStore::default())).unwrap();

    deliver("m1", "From: Marie Dubois <marie@exemple.fr>\nTo: ben@localhost\nSubject: PC très lent\nDate: Thu, 19 Nov 2026 09:42:00 +0100\nMessage-ID: <m1@exemple.fr>\nContent-Type: text/plain; charset=utf-8\n\nBonjour, mon ordinateur est très lent depuis la mise à jour.\n");
    deliver("m2", "From: FAI <noreply@fai.fr>\nTo: ben@localhost\nSubject: Votre facture\nDate: Thu, 12 Nov 2026 07:30:00 +0100\nMessage-ID: <m2@fai.fr>\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=\"zz\"\n\n--zz\nContent-Type: text/plain; charset=utf-8\n\nFacture de novembre ci-jointe.\n--zz\nContent-Type: application/pdf\nContent-Disposition: attachment; filename=\"facture.pdf\"\nContent-Transfer-Encoding: base64\n\nJVBERi0xLjQK\n--zz--\n");
    deliver("m3", "From: Jean Moreau <j.moreau@exemple.fr>\nTo: ben@localhost\nSubject: Devis SSD\nDate: Wed, 18 Nov 2026 17:20:00 +0100\nMessage-ID: <m3@exemple.fr>\nContent-Type: text/html; charset=utf-8\n\n<html><body><p>C&#39;est d'accord pour le <b>devis</b>.</p></body></html>\n");
    let _ = std::process::Command::new("chown").args(["-R", "vmail:vmail", "/tmp/mailtest/mail"]).status();

    // ---- compte IMAP (TLS) + SMTP (TLS)
    let acc = engine
        .add_password_account(
            Account {
                id: String::new(),
                email: "ben@localhost".into(),
                display_name: "Ben — BJMPC Informatique".into(),
                color: String::new(),
                signature: String::new(),
                kind: AccountKind::Imap { imap: conf(10993, Security::Tls), smtp: conf(10465, Security::Tls), username: "ben".into() },
            },
            "secret123",
            true,
        )
        .expect("ajout du compte IMAP");
    let log = |p: SyncProgress| {
        if p.status != "running" {
            eprintln!("[sync] {} {} {}", p.account, p.status, p.message)
        }
    };
    engine.sync_account(&acc.id, &log).expect("synchro IMAP");

    let inbox = engine.list_messages(&ListQuery { unified_inbox: true, ..Default::default() }).unwrap();
    assert_eq!(inbox.len(), 3, "3 messages en boîte de réception");
    let folders = engine.archive().folders(&acc.id).unwrap();
    let names: Vec<_> = folders.iter().map(|f| (f.name.as_str(), f.role.as_str())).collect();
    eprintln!("dossiers : {names:?}");
    // « Sent » (dossier spécial) garde son nom réel car un vrai dossier « Envoyés » existe
    assert!(names.contains(&("Sent", "sent")));
    assert!(names.contains(&("Envoyés", "")));
    assert!(names.contains(&("Corbeille", "trash")));
    assert!(folders.iter().any(|f| f.remote_name == "Envoy&AOk-s"), "nom UTF-7 conservé côté serveur");

    // recherche plein texte hors ligne (corps HTML compris, sans accents)
    let hits = engine.list_messages(&ListQuery { search: Some("tres lent".into()), ..Default::default() }).unwrap();
    assert_eq!(hits.len(), 1);
    let hits = engine.list_messages(&ListQuery { search: Some("devis".into()), ..Default::default() }).unwrap();
    assert_eq!(hits.len(), 1);

    // détail + pièce jointe
    let facture = inbox.iter().find(|m| m.subject == "Votre facture").unwrap();
    assert!(facture.has_attachments);
    let d = engine.message(facture.id).unwrap();
    assert_eq!(d.attachments[0].name, "facture.pdf");
    let out = work.path().join("facture.pdf");
    engine.save_attachment(facture.id, 0, &out).unwrap();
    assert!(std::fs::read(&out).unwrap().starts_with(b"%PDF"));
    assert!(Path::new(&d.path).exists(), "fichier .eml présent dans l'archive");

    // lu sur le serveur
    let lent = inbox.iter().find(|m| m.subject == "PC très lent").unwrap();
    engine.set_seen(lent.id, true).unwrap();
    assert!(server_files("").iter().any(|p| p.to_string_lossy().ends_with(",S")), "drapeau \\Seen posé sur le serveur");

    // suppression : corbeille serveur + corbeille locale, fichier conservé
    let devis = inbox.iter().find(|m| m.subject == "Devis SSD").unwrap();
    engine.delete_message(devis.id).unwrap();
    assert_eq!(server_files(".Trash").len(), 1, "message déplacé dans Trash sur le serveur");
    let trash = engine.list_messages(&ListQuery { local_trash: true, ..Default::default() }).unwrap();
    assert_eq!(trash.len(), 1);

    // message effacé directement sur le serveur : conservé localement, marqué hors serveur
    for f in server_files("") {
        if std::fs::read_to_string(&f).unwrap().contains("Votre facture") {
            std::fs::remove_file(f).unwrap();
        }
    }
    engine.sync_account(&acc.id, &log).unwrap();
    let f = engine.message(facture.id).unwrap();
    assert!(!f.summary.on_server, "marqué supprimé du serveur");
    assert!(Path::new(&f.path).exists(), "mais toujours dans l'archive locale");

    // envoi SMTP + copie dans Envoyés (locale et serveur)
    let att = work.path().join("tarifs.txt");
    std::fs::write(&att, "60 € / heure").unwrap();
    engine
        .send(&Outgoing {
            account_id: acc.id.clone(),
            to: "Marie Dubois <marie@exemple.fr>".into(),
            bcc: "cache@exemple.fr".into(),
            subject: "Re : PC très lent".into(),
            body: "Bonjour Madame Dubois,\n\nJe peux intervenir demain.\n\nBen".into(),
            in_reply_to: "<m1@exemple.fr>".into(),
            references: "<m1@exemple.fr>".into(),
            attachments: vec![OutgoingAttachment { path: att }],
            ..Default::default()
        })
        .expect("envoi");
    let sent_files: Vec<_> = std::fs::read_dir("/tmp/mailtest/smtp-out").unwrap().flatten().collect();
    let last = sent_files.iter().max_by_key(|e| e.file_name()).unwrap();
    let sent_raw = std::fs::read_to_string(last.path()).unwrap();
    assert!(sent_raw.contains("cache@exemple.fr"), "Cci dans l'enveloppe SMTP");
    assert!(!sent_raw.contains("Bcc:"), "pas d'en-tête Cci visible des destinataires");
    assert!(sent_raw.contains("In-Reply-To: <m1@exemple.fr>"));
    assert_eq!(server_files(".Sent").len(), 1, "copie déposée dans Sent sur le serveur");
    engine.sync_account(&acc.id, &log).unwrap();
    let sent = engine.archive().folder_by_role(&acc.id, "sent").unwrap().unwrap();
    let sent_list = engine.list_messages(&ListQuery { folder_id: Some(sent.id), ..Default::default() }).unwrap();
    assert_eq!(sent_list.len(), 1, "copie locale remplacée par la copie serveur, sans doublon");
    assert!(sent_list[0].has_attachments);

    // ---- compte POP3 (STARTTLS) + SMTP (STARTTLS) sur la même boîte
    let pop = engine
        .add_password_account(
            Account {
                id: String::new(),
                email: "ben-pop@localhost".into(),
                display_name: "Ben POP".into(),
                color: String::new(),
                signature: String::new(),
                kind: AccountKind::Pop3 {
                    pop: conf(10110, Security::Starttls),
                    smtp: conf(10587, Security::Starttls),
                    username: "ben".into(),
                    leave_on_server_days: None,
                },
            },
            "secret123",
            true,
        )
        .expect("ajout du compte POP3");
    engine.sync_account(&pop.id, &log).expect("relève POP3");
    let pop_inbox = engine.list_messages(&ListQuery { account_id: Some(pop.id.clone()), ..Default::default() }).unwrap();
    assert_eq!(pop_inbox.len(), server_files("").len(), "POP3 : tous les messages du serveur archivés");
    engine.sync_account(&pop.id, &log).unwrap();
    assert_eq!(engine.list_messages(&ListQuery { account_id: Some(pop.id.clone()), ..Default::default() }).unwrap().len(), pop_inbox.len(), "pas de doublon");

    // IMAP en STARTTLS (port 143)
    engine
        .test_password_account(
            &Account { id: "y".into(), email: "y".into(), display_name: "y".into(), color: String::new(), signature: String::new(),
                kind: AccountKind::Imap { imap: conf(10143, Security::Starttls), smtp: conf(10587, Security::Starttls), username: "ben".into() } },
            "secret123",
        )
        .expect("IMAP STARTTLS + SMTP STARTTLS");

    // mauvais mot de passe : refus clair
    let bad = engine.test_password_account(
        &Account { id: "x".into(), email: "x".into(), display_name: "x".into(), color: String::new(), signature: String::new(),
            kind: AccountKind::Imap { imap: conf(10993, Security::Tls), smtp: conf(10465, Security::Tls), username: "ben".into() } },
        "mauvais",
    );
    eprintln!("mauvais mot de passe -> {:#}", bad.as_ref().unwrap_err());
    assert!(bad.is_err());
    eprintln!("OK : archive dans {}", engine.archive().root().display());
}
