//! `gv` — voir `gv help` et `docs/CLI.md`.
use anyhow::{Context, Result, anyhow, bail};
use guivault_cli::recover::{self, Source};
use guivault_cli::store::Home;
use guivault_cli::vault::Opened;
use guivault_cli::{Prompt, SecretRef};
use std::io::{IsTerminal, Read, Write};
use std::process::ExitCode;

const HELP: &str = "gv — le coffre GuiVault en ligne de commande

  gv login --server <URL> --email <E-MAIL>   se connecter (mot de passe maître, second facteur)
  eval \"$(gv unlock)\"                        déverrouiller dans cette coquille (--raw : la clé seule)
  gv lock                                    fermer la session (GUIVAULT_SESSION ne vaut plus rien)
  gv logout                                  se déconnecter et tout effacer de ce poste
  gv status                                  compte, session, fraîcheur du cache
  gv sync [--accept]                         relire le serveur maintenant (--accept : prendre acte
                                             des manifestes tels qu'il les sert, voir plus bas)

  gv list [--vault V] [--type T] [--json]    les éléments
  gv get <réf|élément> [champ] [--vault V] [-n]
                                             un secret sur la sortie (-n : sans retour à la ligne)
  gv set <réf|élément> [champ] [--vault V]   écrire un champ d'un élément existant : la valeur sur
                                             l'entrée standard (printf %s … | gv set …), sinon
                                             demandée sans écho ; --value V existe, mais se voit ;
                                             --generate [--length N] [--no-symbols] : un mot de
                                             passe tiré au hasard (20 caractères), jamais affiché
  gv create <type> <nom> [champ=valeur]… [--vault V] [--generate [--length N] [--no-symbols]]
                                             créer un élément (login, note, card, identity, aws,
                                             api-key, account) dans le vault personnel ou V ; le
                                             secret sur l'entrée standard, demandé, ou tiré au
                                             hasard ; l'id sur la sortie
  gv delete <réf|élément> [--vault V] [--yes]
                                             l'envoyer à la corbeille (confirmation demandée)
  gv run [--env-file F]… -- <commande…>      la commande, avec les variables gv:// remplacées
  gv attachment list <réf|élément> [--vault V]
                                             les pièces jointes d'un élément
  gv attachment get <réf|élément> [pièce jointe] [--vault V] [-o fichier|-]
                                             la télécharger et la déchiffrer (par défaut : un fichier
                                             à son nom ici, jamais par-dessus un existant ; -o - : la sortie)
  gv ssh [arguments de ssh…]                 ssh, qui reçoit du coffre le mot de passe de l'hôte et le
                                             code 2FA du moment (identifiant dont une URI a cet hôte) ;
                                             le reste se demande sur le terminal (GIT_SSH_COMMAND=\"gv ssh\")
  gv completion bash|zsh|fish                 le script de complétion (source <(gv completion bash),
                                             gv completion fish > ~/.config/fish/completions/gv.fish) ;
                                             les noms des éléments avec la session de la coquille
  gv aws credential-process <accès|réf>      pour `credential_process` dans ~/.aws/config
  gv git-credential get                      credential helper Git
                                             (git config --global credential.helper '!gv git-credential')

  gv recover <source> [--email E] [--key-file F] [--out DOSSIER] [--password-stdin]
                                             tout ressortir en clair, sans serveur ni réseau : d'un
                                             coffre local (dossier ou .zip), d'une sauvegarde du serveur
                                             (.jsonl.gz, avec --email) ou d'un export chiffré

Références : gv://<vault>/<élément>[/<champ>] — noms ou ids, %20 pour une espace ;
champ par défaut : le secret (mot de passe, secret d'une clé d'API, clé AWS…).
Champs usuels : password, username, totp, uri, notes ; sinon tout champ de
l'élément (access-key-id, key-id…) ou un champ personnalisé par son nom.

Manifestes : chaque lecture vérifie que le serveur sert chaque vault tel que ses
membres l'ont laissé (ni version rejouée, ni élément retenu ou revenu). Un écart
est dit sur la sortie d'erreur, sans bloquer la lecture ; il se règle depuis
l'interface web. Après une restauration connue du serveur, `gv sync --accept`.
`gv set` n'écrit pas dans un vault en écart.

Environnement : GUIVAULT_SESSION (clé de session), GV_HOME (dossier de gv).";

struct Terminal;

impl Prompt for Terminal {
    fn password(&self, prompt: &str) -> Result<String> {
        rpassword::prompt_password(prompt).context("lecture du mot de passe sur le terminal")
    }
    fn code(&self, prompt: &str) -> Result<String> {
        rpassword::prompt_password(prompt).context("lecture du code sur le terminal")
    }
}

/// Un nouveau fichier (jamais par-dessus un existant), en `0600` : ce qu'on
/// télécharge d'un coffre est secret par défaut.
fn write_new(path: &str, data: &[u8]) -> Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).with_context(|| format!("écriture de {path}"))?;
    f.write_all(data)?;
    Ok(())
}

/// Les options `--nom valeur` d'une sous-commande, et le reste.
struct Args {
    rest: Vec<String>,
    opts: Vec<(String, String)>,
    flags: Vec<String>,
}

fn parse(args: &[String], with_value: &[&str], flags: &[&str]) -> Result<Args> {
    let mut out = Args {
        rest: vec![],
        opts: vec![],
        flags: vec![],
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--" {
            out.rest.extend(it.by_ref().cloned());
            break;
        }
        if with_value.contains(&a.as_str()) {
            let v = it.next().ok_or_else(|| anyhow!("{a} attend une valeur"))?;
            out.opts.push((a.clone(), v.clone()));
        } else if flags.contains(&a.as_str()) {
            out.flags.push(a.clone());
        } else if a.starts_with('-') && a.len() > 1 {
            bail!("option inconnue : {a} (gv help)");
        } else {
            out.rest.push(a.clone());
        }
    }
    Ok(out)
}

impl Args {
    fn opt(&self, name: &str) -> Option<&str> {
        self.opts.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    fn all(&self, name: &str) -> Vec<&str> {
        self.opts
            .iter()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
            .collect()
    }
    fn flag(&self, name: &str) -> bool {
        self.flags.iter().any(|f| f == name)
    }
}

fn session_env() -> Option<String> {
    std::env::var("GUIVAULT_SESSION").ok().filter(|s| !s.is_empty())
}

fn device_name() -> String {
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|h| h.trim().to_string())
        })
        .filter(|h| !h.is_empty());
    match host {
        Some(h) => format!("gv (CLI) — {h}"),
        None => "gv (CLI)".into(),
    }
}

/// La valeur de `gv set` : l'entrée standard si elle ne vient pas du
/// terminal (un retour à la ligne final retiré), sinon demandée deux fois
/// sans écho. `--value` existe pour les cas sans entrée standard, mais la
/// valeur passe alors par la liste des processus et l'historique du shell.
fn read_value(a: &Args, tty: bool) -> Result<String> {
    if let Some(v) = a.opt("--value") {
        eprintln!(
            "gv : attention, --value laisse la valeur dans l'historique du shell et la liste des processus ; \
             préférez l'entrée standard."
        );
        return Ok(v.to_string());
    }
    if !std::io::stdin().is_terminal() {
        let mut v = String::new();
        std::io::stdin().read_to_string(&mut v)?;
        let v = v
            .strip_suffix('\n')
            .map_or(v.as_str(), |s| s.strip_suffix('\r').unwrap_or(s));
        return Ok(v.to_string());
    }
    if !tty {
        bail!("gv set : la valeur sur l'entrée standard (echo … | gv set …)");
    }
    let first = Terminal.password("Nouvelle valeur : ")?;
    let again = Terminal.password("Encore une fois : ")?;
    if first != again {
        bail!("les deux saisies diffèrent : rien n'est écrit");
    }
    Ok(first)
}

/// `--generate [--length N] [--no-symbols]` : un mot de passe tiré au hasard
/// (`gv set`, `gv create`) ; `None` sans `--generate`.
fn generated(a: &Args) -> Result<Option<String>> {
    if !a.flag("--generate") {
        if a.opt("--length").is_some() || a.flag("--no-symbols") {
            bail!("--length et --no-symbols vont avec --generate");
        }
        return Ok(None);
    }
    let length = match a.opt("--length") {
        Some(n) => n.parse().map_err(|_| anyhow!("--length : un nombre de 4 à 128"))?,
        None => guivault_cli::GENERATED_LENGTH,
    };
    if !(4..=128).contains(&length) {
        bail!("--length : un nombre de 4 à 128");
    }
    Ok(Some(guivault_cli::generate_password(length, !a.flag("--no-symbols"))))
}

/// Le secret d'un élément créé (`gv create`) : l'entrée standard si elle ne
/// vient pas du terminal, sinon demandé deux fois sans écho ; vide : aucun.
fn read_new_secret(label: &str, tty: bool) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        let mut v = String::new();
        std::io::stdin().read_to_string(&mut v)?;
        let v = v
            .strip_suffix('\n')
            .map_or(v.as_str(), |s| s.strip_suffix('\r').unwrap_or(s));
        return Ok(v.to_string());
    }
    if !tty {
        return Ok(String::new());
    }
    let first = Terminal.password(&format!("{label} (Entrée : aucun) : "))?;
    if first.is_empty() {
        return Ok(first);
    }
    if Terminal.password("Encore une fois : ")? != first {
        bail!("les deux saisies diffèrent : rien n'est créé");
    }
    Ok(first)
}

/// `gv` en askpass de ssh (`gv ssh`) : ce que le coffre sait (mot de passe,
/// code 2FA de l'hôte) va sur la sortie, et la sortie d'erreur dit d'où ;
/// le reste (empreinte d'un hôte, phrase de passe d'une clé, question
/// inconnue) est demandé sur le terminal, comme ssh l'aurait fait.
fn askpass(home: &Home, prompt: &str) -> Result<ExitCode> {
    let kind = std::env::var("SSH_ASKPASS_PROMPT").unwrap_or_default();
    if kind.is_empty()
        && let Some(q) = guivault_cli::parse_ssh_prompt(prompt)
    {
        match open(home).and_then(|o| guivault_cli::ssh_answer(&o, &q)) {
            Ok(Some(a)) => {
                eprintln!("gv : {} de « {} »", a.what, a.item);
                println!("{}", a.value);
                return Ok(ExitCode::SUCCESS);
            }
            Ok(None) => {}
            Err(e) => eprintln!("gv : {e:#}"),
        }
    }
    // `confirm` : oui ou non ; `none` : un message à montrer, sans réponse.
    let echo = kind == "confirm" || kind == "none" || prompt.contains("(yes/no");
    let answer = if echo {
        let mut tty = terminal_rw()?;
        write!(tty.1, "{prompt}")?;
        tty.1.flush()?;
        if kind == "none" {
            writeln!(tty.1)?;
            return Ok(ExitCode::SUCCESS);
        }
        let mut line = String::new();
        std::io::BufRead::read_line(&mut tty.0, &mut line)?;
        line.trim_end_matches(['\r', '\n']).to_string()
    } else {
        Terminal.password(prompt)?
    };
    if kind == "confirm" {
        let yes = matches!(answer.trim().to_lowercase().as_str(), "y" | "yes" | "o" | "oui");
        return Ok(if yes { ExitCode::SUCCESS } else { ExitCode::FAILURE });
    }
    println!("{answer}");
    Ok(ExitCode::SUCCESS)
}

/// Le terminal en lecture et en écriture, même quand l'entrée et la sortie
/// sont celles de ssh.
fn terminal_rw() -> Result<(std::io::BufReader<std::fs::File>, std::fs::File)> {
    #[cfg(unix)]
    let (r, w) = (
        std::fs::File::open("/dev/tty"),
        std::fs::OpenOptions::new().write(true).open("/dev/tty"),
    );
    #[cfg(windows)]
    let (r, w) = (
        std::fs::File::open("CONIN$"),
        std::fs::OpenOptions::new().write(true).open("CONOUT$"),
    );
    let (r, w) = (r.context("pas de terminal")?, w.context("pas de terminal")?);
    Ok((std::io::BufReader::new(r), w))
}

/// Les vaults ouverts, cache à jour si possible. Sans session, le mot de
/// passe est demandé si un terminal est là.
fn open(home: &Home) -> Result<Opened> {
    let tty = std::io::stderr().is_terminal();
    let (mut account, unlocked) =
        guivault_cli::unlocked(home, session_env().as_deref(), if tty { Some(&Terminal) } else { None })?;
    let (cache, warning) = guivault_cli::cache(home, &mut account)?;
    if let Some(w) = warning {
        eprintln!("gv : {w}");
    }
    let opened = guivault_cli::open(home, &account, &unlocked, &cache)?;
    for w in &opened.warnings {
        eprintln!("gv : {w}");
    }
    Ok(opened)
}

fn run() -> Result<ExitCode> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = argv.first() else {
        println!("{HELP}");
        return Ok(ExitCode::SUCCESS);
    };
    let args = &argv[1..];
    let home = Home::default_dir()?;
    // Lancé par ssh comme son askpass (`gv ssh`) : la question en argument,
    // la réponse sur la sortie. Une question contient une espace, jamais
    // une commande de gv.
    if std::env::var_os("GV_ASKPASS").is_some() && args.is_empty() && cmd.contains(' ') {
        return askpass(&home, cmd);
    }
    match cmd.as_str() {
        "help" | "--help" | "-h" => println!("{HELP}"),
        "--version" | "version" => println!("gv {}", env!("CARGO_PKG_VERSION")),
        "login" => {
            let a = parse(args, &["--server", "--email"], &[])?;
            let prev = home.account()?;
            let server = a
                .opt("--server")
                .map(str::to_string)
                .or_else(|| prev.as_ref().map(|p| p.server.clone()));
            let email = a
                .opt("--email")
                .map(str::to_string)
                .or_else(|| prev.as_ref().map(|p| p.email.clone()));
            let (Some(server), Some(email)) = (server, email) else {
                bail!("gv login --server https://vault.example.com --email vous@example.com");
            };
            let key = guivault_cli::login(&home, &server, &email, &device_name(), &Terminal)?;
            eprintln!("Connecté. Pour cette coquille : eval \"$(gv unlock)\" — ou :");
            println!("export GUIVAULT_SESSION=\"{key}\"");
        }
        "unlock" => {
            let a = parse(args, &[], &["--raw"])?;
            let key = guivault_cli::unlock(&home, &Terminal)?;
            if a.flag("--raw") {
                println!("{key}");
            } else {
                println!("export GUIVAULT_SESSION=\"{key}\"");
            }
        }
        "lock" => {
            home.lock();
            eprintln!("Session fermée.");
        }
        "logout" => {
            guivault_cli::logout(&home)?;
            eprintln!("Déconnecté ; rien ne reste de ce compte sur ce poste.");
        }
        "status" => {
            let Some(account) = home.account()? else {
                println!("Aucun compte (gv login).");
                return Ok(ExitCode::SUCCESS);
            };
            let unlocked = guivault_cli::unlocked(&home, session_env().as_deref(), None).is_ok();
            let cache = home.cache()?;
            println!("Serveur   {}", account.server);
            println!("Compte    {}", account.email);
            println!("Session   {}", if unlocked { "déverrouillée" } else { "verrouillée" });
            match cache.and_then(|c| c.synced_at) {
                Some(at) => println!(
                    "Cache     {}",
                    at.with_timezone(&chrono::Local).format("%d/%m/%Y %H:%M")
                ),
                None => println!("Cache     vide"),
            }
        }
        "sync" => {
            let a = parse(args, &[], &["--accept"])?;
            let mut account = home.account()?.ok_or_else(|| anyhow!("aucun compte (gv login)"))?;
            let cache = guivault_cli::sync(&home, &mut account)?;
            let n: usize = cache.items.values().map(|v| v.items.len()).sum();
            eprintln!("{n} élément(s) dans {} vault(s).", cache.vaults.len());
            if a.flag("--accept") {
                guivault_cli::accept_manifests(&home, &account, &cache)?;
                eprintln!("Manifestes pris tels que le serveur les sert.");
            }
        }
        "list" => {
            let a = parse(args, &["--vault", "--type"], &["--json"])?;
            let opened = open(&home)?;
            let rows: Vec<_> = opened
                .entries
                .iter()
                .filter(|e| e.kind != "group" && e.kind != "icon")
                .filter(|e| a.opt("--type").is_none_or(|t| t == e.kind))
                .filter(|e| {
                    a.opt("--vault").is_none_or(|v| {
                        let ov = &opened.vaults[e.vault];
                        ov.name.eq_ignore_ascii_case(v) || ov.id.to_string() == v
                    })
                })
                .collect();
            if a.flag("--json") {
                let list: Vec<_> = rows
                    .iter()
                    .map(|e| serde_json::json!({ "id": e.id, "name": e.name, "type": e.kind, "vault": opened.vaults[e.vault].name }))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for e in rows {
                    println!("{}\t{}\t{}\t{}", opened.vaults[e.vault].name, e.kind, e.name, e.id);
                }
            }
        }
        "attachment" | "attachments" => {
            let (sub, rest) = args.split_first().map(|(s, r)| (s.as_str(), r)).unwrap_or(("", &[]));
            let a = parse(rest, &["--vault", "-o", "--output"], &[])?;
            // gv://vault/élément[/pièce jointe], ou élément [pièce jointe].
            let (vault, item, wanted) = match a.rest.as_slice() {
                [one, more @ ..] if one.starts_with("gv://") && more.len() <= 1 => {
                    let r = guivault_cli::parse_ref(one)?;
                    (r.vault, r.item, more.first().cloned().or(r.field))
                }
                [item] => (a.opt("--vault").map(str::to_string), item.clone(), None),
                [item, name] => (a.opt("--vault").map(str::to_string), item.clone(), Some(name.clone())),
                _ => bail!("gv attachment list|get <gv://vault/élément[/pièce jointe] | élément [pièce jointe]>"),
            };
            let opened = open(&home)?;
            let entry = opened.find(vault.as_deref(), &item)?;
            match sub {
                "list" | "ls" => {
                    for att in guivault_cli::attachments(entry) {
                        println!("{}	{}	{}", att.name, att.size, att.id);
                    }
                }
                "get" => {
                    let att = guivault_cli::find_attachment(entry, wanted.as_deref())?;
                    let mut account = home.account()?.ok_or_else(|| anyhow!("aucun compte (gv login)"))?;
                    let target = a.opt("-o").or(a.opt("--output"));
                    // Le nom seul, jamais un chemin choisi par qui a écrit l'élément.
                    let default = std::path::Path::new(&att.name)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .filter(|n| !n.is_empty() && n != "." && n != "..")
                        .unwrap_or_else(|| att.id.to_string());
                    let path = target.map(str::to_string).unwrap_or(default);
                    if path != "-" && std::path::Path::new(&path).exists() {
                        bail!("{path} existe déjà : -o pour un autre nom");
                    }
                    let data =
                        guivault_cli::download_attachment(&home, &mut account, opened.vaults[entry.vault].id, &att)?;
                    if path == "-" {
                        std::io::stdout().write_all(&data)?;
                    } else {
                        write_new(&path, &data)?;
                        eprintln!("« {} » enregistré dans {path} ({} octets).", att.name, data.len());
                    }
                }
                _ => bail!("gv attachment list|get … (gv help)"),
            }
        }
        "get" => {
            let a = parse(args, &["--vault"], &["-n"])?;
            let r = match a.rest.as_slice() {
                [one] if one.starts_with("gv://") => guivault_cli::parse_ref(one)?,
                [item] => SecretRef {
                    vault: a.opt("--vault").map(str::to_string),
                    item: item.clone(),
                    field: None,
                },
                [item, field] => SecretRef {
                    vault: a.opt("--vault").map(str::to_string),
                    item: item.clone(),
                    field: Some(field.clone()),
                },
                _ => bail!("gv get <gv://vault/élément/champ | élément [champ]>"),
            };
            let value = guivault_cli::resolve(&open(&home)?, &r)?;
            if a.flag("-n") {
                print!("{value}");
            } else {
                println!("{value}");
            }
        }
        "create" => {
            let a = parse(args, &["--vault", "--length"], &["--generate", "--no-symbols"])?;
            let [kind, name, rest @ ..] = a.rest.as_slice() else {
                bail!("gv create <type> <nom> [champ=valeur]… [--vault V] [--generate] (gv help)");
            };
            let mut fields: Vec<(String, String)> = Vec::new();
            for f in rest {
                let (k, v) = f
                    .split_once('=')
                    .ok_or_else(|| anyhow!("« {f} » : attendu champ=valeur"))?;
                fields.push((k.trim().to_string(), v.to_string()));
            }
            // Le secret : jamais en argument (historique du shell, liste des
            // processus) sans le dire.
            let secret = guivault_cli::vault::secret_field(kind);
            let given = |f: &str| fields.iter().any(|(k, _)| guivault_cli::vault::same_field(kind, k, f));
            if let Some(secret) = secret
                && given(secret)
            {
                eprintln!(
                    "gv : attention, {secret}=… laisse la valeur dans l'historique du shell et la liste des \
                     processus ; préférez l'entrée standard ou --generate."
                );
            }
            let tty = std::io::stderr().is_terminal();
            let generated = generated(&a)?;
            match (secret, generated) {
                (None, Some(_)) => bail!("« {kind} » n'a pas de secret à tirer au hasard"),
                (Some(secret), _) if given(secret) && a.flag("--generate") => {
                    bail!("{secret}=… ou --generate, pas les deux")
                }
                (Some(secret), Some(v)) => fields.push((secret.to_string(), v)),
                (Some(secret), None) if !given(secret) => {
                    fields.push((secret.to_string(), read_new_secret(secret, tty)?));
                }
                _ => {}
            }
            let (mut account, unlocked) = guivault_cli::unlocked(
                &home,
                session_env().as_deref(),
                if tty { Some(&Terminal) } else { None },
            )?;
            let out = guivault_cli::create(&home, &mut account, &unlocked, a.opt("--vault"), kind, name, &fields)?;
            eprintln!("« {} » créé dans « {} ».", out.item, out.vault);
            println!("{}", out.id);
        }
        "delete" | "rm" => {
            let a = parse(args, &["--vault"], &["--yes", "-y"])?;
            let r = match a.rest.as_slice() {
                [one] if one.starts_with("gv://") => guivault_cli::parse_ref(one)?,
                [item] => SecretRef {
                    vault: a.opt("--vault").map(str::to_string),
                    item: item.clone(),
                    field: None,
                },
                _ => bail!("gv delete <gv://vault/élément | élément> [--vault V] [--yes]"),
            };
            let tty = std::io::stderr().is_terminal() && std::io::stdin().is_terminal();
            if !(a.flag("--yes") || a.flag("-y")) {
                if !tty {
                    bail!("gv delete demande confirmation sur le terminal : --yes pour s'en passer");
                }
                let opened = open(&home)?;
                let e = opened.find(r.vault.as_deref(), &r.item)?;
                eprint!(
                    "Envoyer « {} » ({}, vault « {} ») à la corbeille ? [o/N] ",
                    e.name, e.kind, opened.vaults[e.vault].name
                );
                std::io::stderr().flush()?;
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer)?;
                if !matches!(answer.trim().to_lowercase().as_str(), "o" | "oui" | "y" | "yes") {
                    eprintln!("Rien n'est supprimé.");
                    return Ok(ExitCode::SUCCESS);
                }
            }
            let (mut account, unlocked) = guivault_cli::unlocked(
                &home,
                session_env().as_deref(),
                if tty { Some(&Terminal) } else { None },
            )?;
            let (vault, name) = guivault_cli::delete(&home, &mut account, &unlocked, &r)?;
            eprintln!("« {name} » ({vault}) est dans la corbeille : il se restaure depuis l'interface web.");
        }
        "completion" => {
            let shell = args.first().map(String::as_str).unwrap_or_default();
            let script = guivault_cli::completion::script(shell)
                .ok_or_else(|| anyhow!("gv completion <{}>", guivault_cli::completion::SHELLS.join("|")))?;
            print!("{script}");
        }
        // Pour les scripts de complétion : jamais d'invite ni de réseau.
        "__complete" => {
            let what = args.first().map(String::as_str).unwrap_or_default();
            for n in guivault_cli::completion_names(&home, session_env().as_deref(), what) {
                println!("{n}");
            }
        }
        "ssh" => {
            if session_env().is_none() {
                eprintln!(
                    "gv : pas de session (eval \"$(gv unlock)\") : le mot de passe maître sera demandé à chaque \
                     question de ssh."
                );
            }
            let program = std::env::var("GV_SSH").unwrap_or_else(|_| "ssh".into());
            let exe = std::env::current_exe().context("chemin de gv")?;
            let status = std::process::Command::new(&program)
                .args(args)
                .env("SSH_ASKPASS", exe)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env("GV_ASKPASS", "1")
                .status()
                .with_context(|| format!("lancement de {program}"))?;
            return Ok(ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8));
        }
        "set" => {
            let a = parse(
                args,
                &["--vault", "--value", "--length"],
                &["--generate", "--no-symbols"],
            )?;
            let r = match a.rest.as_slice() {
                [one] if one.starts_with("gv://") => guivault_cli::parse_ref(one)?,
                [item] => SecretRef {
                    vault: a.opt("--vault").map(str::to_string),
                    item: item.clone(),
                    field: None,
                },
                [item, field] => SecretRef {
                    vault: a.opt("--vault").map(str::to_string),
                    item: item.clone(),
                    field: Some(field.clone()),
                },
                _ => bail!("gv set <gv://vault/élément/champ | élément [champ]> (la valeur sur l'entrée standard)"),
            };
            let tty = std::io::stderr().is_terminal();
            let generated = generated(&a)?;
            let generate = generated.is_some();
            if generate && a.opt("--value").is_some() {
                bail!("--generate ou --value, pas les deux");
            }
            let value = match generated {
                Some(v) => v,
                None => read_value(&a, tty)?,
            };
            let (mut account, unlocked) = guivault_cli::unlocked(
                &home,
                session_env().as_deref(),
                if tty { Some(&Terminal) } else { None },
            )?;
            let out = guivault_cli::set(
                &home,
                &mut account,
                &unlocked,
                &r,
                &value,
                if tty { Some(&Terminal) } else { None },
            )?;
            for w in &out.warnings {
                eprintln!("gv : {w}");
            }
            if out.changed && generate {
                eprintln!(
                    "« {} » ({}) : {} modifié, tiré au hasard ({} caractères) — gv get pour le lire.",
                    out.item,
                    out.vault,
                    out.field,
                    value.chars().count()
                );
            } else if out.changed {
                eprintln!("« {} » ({}) : {} modifié.", out.item, out.vault, out.field);
            } else {
                eprintln!(
                    "« {} » ({}) : {} a déjà cette valeur, rien n'est écrit.",
                    out.item, out.vault, out.field
                );
            }
            if out.copies > 0 {
                eprintln!("{} copie(s) du compte mise(s) à jour.", out.copies);
            }
        }
        "run" => {
            let a = parse(args, &["--env-file"], &[])?;
            let (program, rest) = a
                .rest
                .split_first()
                .ok_or_else(|| anyhow!("gv run [--env-file F] -- <commande…>"))?;
            let mut env: Vec<(String, String)> = std::env::vars().collect();
            for f in a.all("--env-file") {
                let text = std::fs::read_to_string(f).with_context(|| format!("lecture de {f}"))?;
                env.extend(guivault_cli::parse_env_file(&text));
            }
            let mut cmd = std::process::Command::new(program);
            cmd.args(rest);
            for (k, v) in &env {
                cmd.env(k, v);
            }
            if env.iter().any(|(_, v)| v.starts_with("gv://")) {
                for (k, v) in guivault_cli::resolve_env(&open(&home)?, &env)? {
                    cmd.env(k, v);
                }
            }
            let status = cmd.status().with_context(|| format!("lancement de {program}"))?;
            return Ok(ExitCode::from(status.code().unwrap_or(1).clamp(0, 255) as u8));
        }
        "aws" => match args {
            [sub, target] if sub == "credential-process" => {
                println!("{}", guivault_cli::aws_credential_process(&open(&home)?, target)?);
            }
            _ => bail!("gv aws credential-process <accès AWS | gv://…>"),
        },
        "git-credential" => {
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input)?;
            // `store` et `erase` : le coffre s'écrit ailleurs (interface web,
            // Guiterm) ; on laisse Git continuer.
            if args.first().map(String::as_str) == Some("get")
                && let Some(out) = guivault_cli::git_credential(&open(&home)?, &input)
            {
                print!("{out}");
            }
        }
        "recover" => {
            let a = parse(args, &["--email", "--out", "--key-file"], &["--password-stdin"])?;
            let [path] = a.rest.as_slice() else {
                bail!(
                    "gv recover <coffre local | sauvegarde .jsonl.gz | export.json> [--email E] [--key-file F] [--out DOSSIER]"
                );
            };
            let source = Source::detect(std::path::Path::new(path))?;
            let email = a.opt("--email");
            if matches!(source, Source::Backup(_)) && email.is_none() {
                bail!("une sauvegarde du serveur contient tous les comptes : précisez --email");
            }
            let plain_export = matches!(source, Source::Export(_))
                && std::fs::read_to_string(path).is_ok_and(|t| t.contains("\"guivault-export\""));
            let password = if plain_export {
                None
            } else if a.flag("--password-stdin") {
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                Some(line.trim_end_matches(['\r', '\n']).to_string())
            } else {
                Some(Terminal.password(&source.password_prompt(email))?)
            };
            let pw = password.as_deref().unwrap_or_default();
            let key_file = match a.opt("--key-file") {
                Some(f) => Some(std::fs::read(f).with_context(|| format!("lecture du fichier clé {f}"))?),
                None => None,
            };
            if key_file.is_some() && !matches!(source, Source::Local(_) | Source::Archive(_)) {
                bail!("--key-file ne sert qu'à un coffre local");
            }
            let rec = match &source {
                Source::Local(dir) => recover::from_local(dir, pw, key_file.as_deref())?,
                Source::Archive(file) => recover::from_archive(file, pw, key_file.as_deref())?,
                Source::Backup(file) => recover::from_backup(file, email.unwrap_or_default(), pw)?,
                Source::Export(file) => recover::from_export(file, password.as_deref())?,
            };
            for w in &rec.warnings {
                eprintln!("gv : {w}");
            }
            let out = a.opt("--out").map(std::path::PathBuf::from).unwrap_or_else(|| {
                std::path::PathBuf::from(format!(
                    "guivault-recover-{}",
                    chrono::Local::now().format("%Y%m%d-%H%M%S")
                ))
            });
            recover::write(&rec, &out)?;
            eprintln!(
                "{} vault(s), {} élément(s), {} pièce(s) jointe(s) → {}",
                rec.vaults.len(),
                rec.item_count(),
                rec.file_count(),
                out.display()
            );
            eprintln!("En clair : importez les .json (Outils › Importer) puis effacez ce dossier.");
        }
        other => bail!("commande inconnue : {other} (gv help)"),
    }
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(e) => {
            eprintln!("gv : {e:#}");
            ExitCode::from(1)
        }
    }
}
