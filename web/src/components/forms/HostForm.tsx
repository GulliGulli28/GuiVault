import { useState } from "react";
import type { VaultIndex } from "../../lib/entities";
import { uuid } from "../../lib/bytes";
import type { Account, AuthMethod, CustomIcon, EnvVar, Host, HostKind, HostSecrets, Payload, PersistentShellMode } from "../../lib/types";
import { HOST_KIND_LABELS } from "../ItemView";
import { IconField } from "../IconPicker";
import { IconClose, IconDocker, IconHosts, IconKubernetes, IconMonitor } from "../ui-icons";
import { PasswordInput } from "../ui";
import { Checkbox, Field, FormShell, GroupSelect, HostSelect, TagsInput, parsePort, useSeed } from "./common";
import { t } from "../../lib/i18n";
import { withAccount } from "../../lib/accounts";
import { AccountButton, LinkedAccount } from "./AccountLink";

type AuthKind = "password" | "agent" | "keyboardInteractive" | "privateKey";

const HOST_KINDS: { key: HostKind; Icon: (p: { size?: number }) => React.ReactNode }[] = [
  { key: "ssh", Icon: IconHosts },
  { key: "dockerExec", Icon: IconDocker },
  { key: "k8sExec", Icon: IconKubernetes },
  { key: "rdp", Icon: IconMonitor },
];

function authKindOf(a: AuthMethod): AuthKind {
  return typeof a === "string" ? a : "privateKey";
}

/** Le formulaire d'hôte de Guiterm, moins ce qui demande la machine (test
 * de la commande de proxy, parcours du disque, aperçu d'icône). Les champs
 * que ce formulaire ne connaît pas (`source`, `lastFacts`…) sont conservés
 * tels quels. */
export function HostForm({ initial, index, defaultGroupId, onSave, onCancel, onAddIcon }: {
  initial?: { host: Host; secrets?: HostSecrets };
  index: VaultIndex;
  defaultGroupId?: string | null;
  onSave: (p: Payload) => Promise<void>;
  onCancel: () => void;
  onAddIcon?: (icon: CustomIcon) => Promise<void>;
}) {
  const seed = useSeed(initial, (p) => (p.kind === "host" ? p : undefined));
  const h = seed?.host;
  const s = seed?.secrets ?? {};
  const [label, setLabel] = useState(h?.label ?? "");
  const [kind, setKind] = useState<HostKind>(h?.kind ?? "ssh");
  const [address, setAddress] = useState(h?.address ?? "");
  const [port, setPort] = useState(String(h?.port ?? 22));
  const [username, setUsername] = useState(h?.username ?? "");
  const [authKind, setAuthKind] = useState<AuthKind>(h ? authKindOf(h.auth) : "password");
  const pk = h && typeof h.auth === "object" ? h.auth.privateKey : null;
  const [keyId, setKeyId] = useState<string | null>(pk?.keyId ?? null);
  const [keyPath, setKeyPath] = useState(pk?.path ?? "");
  const [certPath, setCertPath] = useState(pk?.certPath ?? "");
  const [password, setPassword] = useState(s.password ?? "");
  const [passphrase, setPassphrase] = useState(s.passphrase ?? "");
  const [dockerVia, setDockerVia] = useState<string | null>(h?.dockerViaHostId ?? null);
  const [groupId, setGroupId] = useState<string | null>(h?.groupId ?? defaultGroupId ?? null);
  const [jumpVia, setJumpVia] = useState<string[]>(h?.jumpVia ?? []);
  const [proxyCommand, setProxyCommand] = useState(h?.proxyCommand ?? "");
  const [tags, setTags] = useState<string[]>(h?.tags ?? []);
  const [startupSnippets, setStartupSnippets] = useState<string[]>(h?.startupSnippets ?? []);
  const [envVars, setEnvVars] = useState<(EnvVar & { secretValue: string })[]>(
    (h?.envVars ?? []).map((v) => ({ ...v, secretValue: v.secret ? s.env?.[v.key] ?? "" : "" })),
  );
  const [icon, setIcon] = useState<string | null>(h?.icon ?? null);
  const [keepalive, setKeepalive] = useState(String(h?.keepaliveIntervalSecs ?? 0));
  const [agentForward, setAgentForward] = useState(h?.agentForward ?? false);
  const [persistentShell, setPersistentShell] = useState<PersistentShellMode>(h?.persistentShell ?? "off");
  const [accountId, setAccountId] = useState<string | null>(typeof h?.accountId === "string" ? h.accountId : null);
  const account = accountId ? index.accounts.find((a) => a.id === accountId) : undefined;
  const linkTo = (a: Account | null) => {
    setAccountId(a?.id ?? null);
    if (a) {
      setUsername(a.username);
      setPassword(a.password);
    }
  };

  const showPort = kind === "ssh" || kind === "rdp";
  const showAuth = kind === "ssh" || kind === "rdp";
  const sshExtras = kind === "ssh";
  const addressLabel = kind === "dockerExec" ? t("Socket ou hôte du démon Docker") : kind === "k8sExec" ? t("Contexte kubeconfig") : t("Adresse");
  const usernameLabel = kind === "k8sExec" ? t("Namespace par défaut") : t("Utilisateur");

  const buildAuth = (): AuthMethod => {
    if (!showAuth) return "password";
    if (authKind === "privateKey") return { privateKey: { path: keyPath.trim(), keyId, certPath: certPath.trim() || null } };
    return authKind;
  };

  const save = async () => {
    const id = h?.id ?? uuid();
    const { accountId: _, ...rest } = h ?? {};
    const host: Host = {
      ...(rest as Partial<Host>),
      id,
      label: label.trim(),
      kind,
      address: address.trim(),
      port: parsePort(port, kind === "rdp" ? 3389 : 22),
      username: username.trim(),
      auth: buildAuth(),
      dockerViaHostId: kind === "dockerExec" ? dockerVia : null,
      groupId,
      jumpVia: proxyCommand.trim() ? [] : jumpVia,
      proxyCommand: proxyCommand.trim() || null,
      tags,
      startupSnippets,
      envVars: envVars.map(({ key, value, secret }) => ({ key: key.trim(), value: secret ? "" : value, secret: !!secret })).filter((v) => v.key),
      icon: icon ?? undefined,
      keepaliveIntervalSecs: Number.parseInt(keepalive, 10) > 0 ? Number.parseInt(keepalive, 10) : null,
      agentForward: sshExtras && authKind === "agent" ? agentForward : false,
      persistentShell,
    };
    if (host.icon === undefined) delete host.icon;
    if (showAuth && accountId) host.accountId = accountId;
    const secrets: HostSecrets = {};
    if (showAuth && authKind === "password" && password) secrets.password = password;
    if (showAuth && authKind === "privateKey" && !keyId && passphrase) secrets.passphrase = passphrase;
    const env: Record<string, string> = {};
    for (const v of envVars) if (v.secret && v.key.trim()) env[v.key.trim()] = v.secretValue;
    if (Object.keys(env).length) secrets.env = env;
    // Relié : la copie du compte tel qu'il est maintenant.
    const p: Payload = { kind: "host", host, secrets };
    await onSave(showAuth && account ? withAccount(p, account) ?? p : p);
  };

  const validate = () => {
    if (!label.trim()) return t("Le nom est obligatoire.");
    if (kind !== "dockerExec" && !address.trim()) return `${addressLabel} : obligatoire.`;
    if (kind === "dockerExec" && !dockerVia && !address.trim()) return t("Indiquez le socket du démon, ou un hôte SSH relais.");
    if (showAuth && authKind === "privateKey" && !keyId && !keyPath.trim()) return t("Choisissez une clé du trousseau ou indiquez son chemin.");
    return null;
  };

  const move = <T,>(list: T[], i: number, d: -1 | 1) => {
    const next = [...list];
    const j = i + d;
    if (j < 0 || j >= next.length) return list;
    [next[i], next[j]] = [next[j], next[i]];
    return next;
  };

  const otherHosts = index.hosts.filter((x) => x.id !== h?.id && (x.kind ?? "ssh") === "ssh");

  return (
    <FormShell title={initial ? t("Modifier « {0} »", initial.host.label) : t("Nouvel hôte")} onSave={save} onCancel={onCancel} validate={validate}>
      <Field label={t("Nom")}>
        <input value={label} onChange={(e) => setLabel(e.target.value)} autoFocus className="input" />
      </Field>

      <Field group label={t("Type de connexion")}>
        <div className="grid grid-cols-2 gap-1.5">
          {HOST_KINDS.map(({ key, Icon }) => (
            <button
              key={key}
              type="button"
              onClick={() => {
                setKind(key);
                if (key === "rdp") {
                  setAuthKind("password");
                  if (!h && port === "22") setPort("3389");
                }
              }}
              aria-pressed={kind === key}
              className={`btn justify-start ${kind === key ? "btn-toggled border-[color-mix(in_srgb,var(--c-accent)_40%,transparent)]" : "btn-secondary text-[var(--c-text-secondary)]"}`}
            >
              <Icon size={14} /> {HOST_KIND_LABELS[key]}
            </button>
          ))}
        </div>
      </Field>

      <div className={showPort ? "grid grid-cols-[1fr_5.5rem] gap-2" : ""}>
        <Field label={addressLabel}>
          <input
            value={address}
            onChange={(e) => setAddress(e.target.value)}
            placeholder={kind === "dockerExec" ? (dockerVia ? t("ignoré : voir l'hôte SSH relais") : "unix:///var/run/docker.sock") : kind === "k8sExec" ? "mon-cluster" : "srv.example.com"}
            disabled={kind === "dockerExec" && !!dockerVia}
            className="input input-mono disabled:opacity-40"
          />
        </Field>
        {showPort && (
          <Field label={t("Port")}>
            <input value={port} onChange={(e) => setPort(e.target.value)} inputMode="numeric" className="input input-mono" />
          </Field>
        )}
      </div>
      {kind === "dockerExec" && (
        <Field label={t("Via un hôte SSH (bastion)")} hint={dockerVia ? t("Le démon Docker par défaut de cet hôte SSH sera utilisé ; le socket ci-dessus est ignoré.") : t("Utile quand le démon distant n'expose pas de port TCP.")}>
          <HostSelect index={index} value={dockerVia} onChange={setDockerVia} exclude={h?.id} />
        </Field>
      )}
      {kind === "k8sExec" && <p className="help-text -mt-1.5">{t("Authentifié par kubeconfig ; le pod se choisit à la connexion.")}</p>}

      {showAuth && accountId ? <LinkedAccount accounts={index.accounts} value={accountId} username={username} usernameLabel={usernameLabel} withPassword={authKind === "password"} onChange={linkTo} /> : (
        <div className="flex items-end gap-1.5">
          <Field label={usernameLabel} className="min-w-0 flex-1">
            <input value={username} onChange={(e) => setUsername(e.target.value)} className="input" />
          </Field>
          {showAuth && <AccountButton accounts={index.accounts} onChange={linkTo} />}
        </div>
      )}

      {showAuth && (
        <Field label={t("Authentification")}>
          <select value={authKind} onChange={(e) => setAuthKind(e.target.value as AuthKind)} className="input" disabled={kind === "rdp"}>
            <option value="password">{t("Mot de passe")}</option>
            <option value="privateKey">{t("Clé privée")}</option>
            <option value="agent">{t("Agent SSH")}</option>
            <option value="keyboardInteractive">{t("Keyboard-interactive (MFA / OTP)")}</option>
          </select>
        </Field>
      )}
      {showAuth && authKind === "agent" && sshExtras && (
        <Checkbox checked={agentForward} onChange={setAgentForward} label={t("Transférer l'agent SSH")} hint={t("Seulement vers un hôte de confiance.")} />
      )}
      {showAuth && authKind === "privateKey" && (
        <>
          <Field label={t("Clé du trousseau")} hint={t("Une clé du vault : son contenu et sa passphrase la suivent.")}>
            <select value={keyId ?? ""} onChange={(e) => setKeyId(e.target.value || null)} className="input">
              <option value="">{t("— par chemin —")}</option>
              {index.keys.map((k) => <option key={k.id} value={k.id}>{k.name}</option>)}
            </select>
          </Field>
          {!keyId && (
            <Field label={t("Chemin de la clé privée")} hint={t("Sur la machine qui se connecte.")}>
              <input value={keyPath} onChange={(e) => setKeyPath(e.target.value)} placeholder="~/.ssh/id_ed25519" className="input input-mono" />
            </Field>
          )}
          <Field label={t("Certificat (optionnel)")} hint={t("Certificat OpenSSH présenté avec la clé.")}>
            <input value={certPath} onChange={(e) => setCertPath(e.target.value)} placeholder="~/.ssh/id_ed25519-cert.pub" className="input input-mono" />
          </Field>
        </>
      )}
      {showAuth && (authKind === "password" ? !accountId : authKind === "privateKey" && !keyId) && (
        <Field label={authKind === "password" ? t("Mot de passe") : t("Passphrase (optionnelle)")}>
          <PasswordInput value={authKind === "password" ? password : passphrase} onChange={authKind === "password" ? setPassword : setPassphrase} autoComplete="off" />
        </Field>
      )}

      {sshExtras && (
        <Field group label={t("Chaîne de bastions")} hint={t("Dans l'ordre de traversée · exclut la commande de proxy.")}>
          <div className="space-y-1">
            {jumpVia.map((id, i) => (
              <div key={`${id}-${i}`} className="flex items-center gap-1">
                <span className="input flex items-center">{otherHosts.find((x) => x.id === id)?.label ?? t("hôte inconnu ({0})", id.slice(0, 8))}</span>
                <button type="button" onClick={() => setJumpVia(move(jumpVia, i, -1))} disabled={i === 0} aria-label={t("Monter")} className="btn btn-ghost btn-sm btn-icon disabled:opacity-20">↑</button>
                <button type="button" onClick={() => setJumpVia(move(jumpVia, i, 1))} disabled={i === jumpVia.length - 1} aria-label={t("Descendre")} className="btn btn-ghost btn-sm btn-icon disabled:opacity-20">↓</button>
                <button type="button" onClick={() => setJumpVia(jumpVia.filter((_, j) => j !== i))} aria-label={t("Retirer")} className="btn btn-ghost btn-sm btn-icon hover:text-[var(--c-danger)]"><IconClose size={11} /></button>
              </div>
            ))}
            <select value="" onChange={(e) => { if (e.target.value) setJumpVia([...jumpVia, e.target.value]); }} className="input" disabled={!!proxyCommand.trim()}>
              <option value="">{t("Ajouter un relais…")}</option>
              {otherHosts.filter((x) => !jumpVia.includes(x.id)).map((x) => <option key={x.id} value={x.id}>{x.label}</option>)}
            </select>
          </div>
        </Field>
      )}
      {sshExtras && (
        <Field label={t("Commande de proxy")} hint={t("ProxyCommand OpenSSH (%h, %p, %r) · remplace les bastions.")}>
          <input value={proxyCommand} onChange={(e) => setProxyCommand(e.target.value)} placeholder={t("aws ssm start-session --target %h --document-name AWS-StartSSHSession --parameters portNumber=%p")} className="input input-mono" />
        </Field>
      )}

      <Field label={t("Dossier")}>
        <GroupSelect groups={index.groups} value={groupId} onChange={setGroupId} />
      </Field>
      <Field label={t("Étiquettes")}>
        <TagsInput value={tags} onChange={setTags} />
      </Field>
      <Field group label={t("Icône")} hint={t("Sans choix : celle du genre d'hôte.")}>
        <IconField value={icon} onChange={setIcon} customIcons={index.icons} onAddIcon={onAddIcon} fallback={(() => { const K = HOST_KINDS.find((k) => k.key === kind)?.Icon ?? IconHosts; return <K size={14} />; })()} />
      </Field>

      {kind !== "rdp" && (
        <Field group label={t("Snippets au démarrage")}>
          <div className="space-y-1">
            {startupSnippets.map((id, i) => (
              <div key={`${id}-${i}`} className="flex items-center gap-1">
                <span className="input flex items-center">{index.snippets.find((x) => x.id === id)?.name ?? t("snippet inconnu ({0})", id.slice(0, 8))}</span>
                <button type="button" onClick={() => setStartupSnippets(move(startupSnippets, i, -1))} disabled={i === 0} aria-label={t("Monter")} className="btn btn-ghost btn-sm btn-icon disabled:opacity-20">↑</button>
                <button type="button" onClick={() => setStartupSnippets(move(startupSnippets, i, 1))} disabled={i === startupSnippets.length - 1} aria-label={t("Descendre")} className="btn btn-ghost btn-sm btn-icon disabled:opacity-20">↓</button>
                <button type="button" onClick={() => setStartupSnippets(startupSnippets.filter((_, j) => j !== i))} aria-label={t("Retirer")} className="btn btn-ghost btn-sm btn-icon hover:text-[var(--c-danger)]"><IconClose size={11} /></button>
              </div>
            ))}
            <select value="" onChange={(e) => { if (e.target.value) setStartupSnippets([...startupSnippets, e.target.value]); }} className="input">
              <option value="">{t("Ajouter un snippet…")}</option>
              {index.snippets.filter((x) => !startupSnippets.includes(x.id)).map((x) => <option key={x.id} value={x.id}>{x.name}</option>)}
            </select>
          </div>
        </Field>
      )}

      {kind !== "rdp" && (
        <Field group label={t("Variables d'environnement")} hint={t("Une variable secrète est chiffrée à part.")}>
          <div className="space-y-1">
            {envVars.map((v, i) => (
              <div key={i} className="grid grid-cols-[1fr_1fr_auto_auto] items-center gap-1">
                <input value={v.key} onChange={(e) => setEnvVars(envVars.map((x, j) => (j === i ? { ...x, key: e.target.value } : x)))} placeholder="NOM" className="input input-mono" />
                {v.secret ? (
                  <PasswordInput value={v.secretValue} onChange={(val) => setEnvVars(envVars.map((x, j) => (j === i ? { ...x, secretValue: val } : x)))} autoComplete="off" />
                ) : (
                  <input value={v.value} onChange={(e) => setEnvVars(envVars.map((x, j) => (j === i ? { ...x, value: e.target.value } : x)))} placeholder="valeur" className="input input-mono" />
                )}
                <label className="flex items-center gap-1 text-[11px] text-[var(--c-text-muted)]" title={t("Valeur secrète")}>
                  <input type="checkbox" checked={!!v.secret} onChange={(e) => setEnvVars(envVars.map((x, j) => (j === i ? { ...x, secret: e.target.checked } : x)))} />
                  {t("secret")}
                </label>
                <button type="button" onClick={() => setEnvVars(envVars.filter((_, j) => j !== i))} aria-label={t("Retirer")} className="btn btn-ghost btn-sm btn-icon hover:text-[var(--c-danger)]"><IconClose size={11} /></button>
              </div>
            ))}
            <button type="button" onClick={() => setEnvVars([...envVars, { key: "", value: "", secret: false, secretValue: "" }])} className="btn btn-secondary btn-sm">{t("Ajouter une variable")}</button>
          </div>
        </Field>
      )}

      {sshExtras && (
        <div className="grid grid-cols-2 gap-2">
          <Field label={t("Keepalive (s, 0 = désactivé)")}>
            <input value={keepalive} onChange={(e) => setKeepalive(e.target.value)} inputMode="numeric" className="input" />
          </Field>
          <Field label={t("Session persistante")}>
            <select value={persistentShell} onChange={(e) => setPersistentShell(e.target.value as PersistentShellMode)} className="input">
              <option value="off">{t("Désactivée")}</option>
              <option value="tmux">{t("tmux")}</option>
            </select>
          </Field>
        </div>
      )}
    </FormShell>
  );
}
