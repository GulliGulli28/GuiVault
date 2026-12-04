import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { copiesFor, duplicateOf } from "../lib/duplicates";
import type { PageContext } from "../App";
import { api, errorMessage, supports } from "../lib/api";
import { autoTypeBridge } from "../lib/platform";
import { performAutoType } from "./AutoType";
import { filterEntities, indexItems, SORT_LABELS, toEntities, withParent, type SortMode } from "../lib/entities";
import { plainShortcut } from "../lib/keyboard";
import { uuid } from "../lib/bytes";
import { isSecret, primarySecret, primaryUser, uriHost, withArticle } from "../lib/items";
import { withEntity } from "../lib/bulk";
import { parseTotp, totpCode } from "../lib/totp";
import { ACCENT_COLORS } from "../lib/preferences";
import { setVaultColor, useVaultColors, VAULT_COLORS, vaultColor, vaultColorName } from "../lib/vaultColors";
import { pinnedEmailFor } from "../lib/pins";
import { navigate } from "../lib/route";
import { problemItem, problemText, type ManifestProblem } from "../lib/manifest";
import { acceptIntegrity, repairItemKeys, changeItem, deleteItem, findVault, loadItems, moveItem, payloadEntity, payloadName, putPayload, RevisionConflict, type DecodedItem, type VaultView } from "../lib/session";
import { canManage, canWrite, KIND_LABELS, KIND_LABELS_PLURAL, ROLE_HINTS, ROLE_LABELS, type CustomIcon, type GuiVaultEntity, type ItemKind, type Payload } from "../lib/types";
import { ConfirmDialog } from "./ConfirmDialog";
import { useReprompt } from "./Reprompt";
import { needsReprompt } from "../lib/reprompt";
import { forUse, resolveAll } from "../lib/references";
import { ReferenceNotice } from "./ReferenceNotice";
import { ItemTile, ItemTree, KIND_ICONS, type FolderNaming } from "./ItemTree";
import { ItemView } from "./ItemView";
import { ItemForm } from "./forms/ItemForm";
import { IconDots, IconFolderPlus, IconHistory, IconLink, IconShieldClock, IconSort, IconStar, IconTools, IconUsers } from "./secret-icons";
import { ShareLinkDialog } from "./SendsPage";
import { ItemHistory } from "./ItemHistory";
import { AttachmentsPanel } from "./AttachmentsPanel";
import { IntegrityBanner } from "./IntegrityBanner";
import { useMerge } from "./MergeDialog";
import { linkedItems, syncLinked } from "../lib/accounts";
import { AccountCallout } from "./AccountCallout";
import { RightsDialog } from "./RightsDialog";
import { canWriteItem, loadRights, NO_RIGHTS, type VaultRights } from "../lib/rights";
import { fillMissingIcons, localSiteIcons, siteIconSource } from "../lib/siteIcon";
import { ShortcutsHelp } from "./ShortcutsHelp";
import { ItemAside } from "./ItemAside";
import { NewVaultDialog } from "./NewVault";
import { BubbleButton } from "./BubbleButton";
import { BulkBar } from "./BulkBar";
import { putVaultItems, useAllItems } from "../lib/allItems";
import { IconCheck, IconChevronDown, IconChevronRight, IconCopy, IconEdit, IconExternal, IconFolder, IconKeyboard, IconLock, IconPlus, IconRefresh, IconSearch, IconSettings, IconTrash, IconVault } from "./ui-icons";
import { copyText, Dropdown, formatAgo, formatWhen, Loading, Modal, useDelayed } from "./ui";
import { PaneHandle, usePersistedPane } from "../hooks/usePersistedPane";
import { NARROW, TOUCH, useMediaQuery } from "../hooks/useMediaQuery";
import { plural, t } from "../lib/i18n";
import { takeDraft, usePendingDraft } from "../lib/pendingDraft";

/** `groupId` : le dossier où créer (bouton « + » d'un dossier) ; absent, le
 * dossier de l'élément sélectionné. */
type Mode = { kind: "view" } | { kind: "edit"; draft?: Payload } | { kind: "new"; itemKind: ItemKind; groupId?: string | null; draft?: Payload };

/** Les entrées du menu « Nouveau » : les secrets d'abord, puis les entités
 * Guiterm, un trait entre les deux. */
export const NEW_KINDS: (ItemKind | "sep")[] = ["login", "account", "note", "card", "identity", "api-key", "aws", "sep", "host", "group", "sql-connection", "key", "snippet", "runbook", "icon"];

type Filter = "all" | "favorites" | ItemKind;
/** Les filtres proposés, dans l'ordre ; ceux sans élément sont masqués. */
const FILTERS: Filter[] = ["all", "favorites", "login", "account", "note", "card", "identity", "api-key", "aws", "host", "sql-connection", "key", "snippet", "runbook", "group", "icon"];

/** Un vault : son contenu à gauche, la fiche ou le formulaire à droite. */
export function VaultPage({ ctx, vaultId, itemId, create }: { ctx: PageContext; vaultId: string; itemId?: string; create?: string }) {
  const vault = findVault(ctx.session, vaultId);
  if (!vault) return <p className="p-6 text-[13px] text-[var(--c-text-muted)]">{t("Ce vault n'existe pas (ou plus).")}</p>;
  const kind = NEW_KINDS.find((k): k is ItemKind => k !== "sep" && k === create);
  return <VaultBody key={vault.id} ctx={ctx} vault={vault} itemId={itemId} create={kind} />;
}

const SORT_KEY = "guivault.sort";

function loadSort(): SortMode {
  try {
    const v = localStorage.getItem(SORT_KEY);
    return v === "updated" || v === "created" ? v : "name";
  } catch {
    return "name";
  }
}

function VaultBody({ ctx, vault, itemId, create }: { ctx: PageContext; vault: VaultView; itemId?: string; create?: ItemKind }) {
  const [items, setItems] = useState<DecodedItem[] | null>(null);
  /** Les écarts au manifeste de la dernière lecture : tant qu'il y en a, le
   * vault est en lecture seule d'ici (`IntegrityError`). */
  const [problems, setProblems] = useState<ManifestProblem[]>([]);
  const [loading, setLoading] = useState(true);
  // Tous les vaults : la colonne « Sécurité » cherche les réutilisations.
  const { items: everything } = useAllItems(ctx.session, ctx.error);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("all");
  const [selected, setSelected] = useState<string | null>(itemId ?? null);
  const [mode, setMode] = useState<Mode>({ kind: "view" });
  const [sort, setSortState] = useState<SortMode>(loadSort);
  const [help, setHelp] = useState(false);
  // Stable : `useModalSurface` rend le focus à l'ouvreur quand `onClose`
  // change, ce qu'une fonction recréée à chaque rendu ferait sans cesse.
  const closeHelp = useCallback(() => setHelp(false), []);
  const filterRef = useRef<HTMLInputElement>(null);
  const setSort = (s: SortMode) => {
    setSortState(s);
    try {
      localStorage.setItem(SORT_KEY, s);
    } catch {
      // sans stockage, le tri vaut pour la session
    }
  };
  // Ouvert depuis la recherche globale : l'élément demandé, sans filtre qui
  // le cacherait.
  useEffect(() => {
    if (!itemId) return;
    setSelected(itemId);
    setMode({ kind: "view" });
    setQuery("");
    setFilter("all");
  }, [itemId]);
  // Créer, demandé depuis l'accueil (`#/vault/<id>/new/<genre>`).
  useEffect(() => {
    if (!create || !canWrite(vault.role)) return;
    // Un dossier se nomme dans la liste, à la racine.
    if (create === "group") setNaming({ mode: "create", parentId: null });
    else setMode({ kind: "new", itemKind: create });
  }, [create, vault.role]);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [history, setHistory] = useState(false);
  // Stable, comme `closeHelp` : `useModalSurface` rend le focus à l'ouvreur
  // quand `onClose` change.
  const closeHistory = useCallback(() => setHistory(false), []);
  const [sharing, setSharing] = useState(false);
  const closeSharing = useCallback(() => setSharing(false), []);
  /** Remis par un accès d'urgence : lecture seule, sans corbeille, historique
   * ni réglages (ce compte n'en est pas membre). */
  const emergency = vault.emergency;
  const [moveTo, setMoveTo] = useState<VaultView | null>(null);
  const [copyTo, setCopyTo] = useState<VaultView | null>(null);
  const [newMenu, setNewMenu] = useState(false);
  const closeNewMenu = useCallback(() => setNewMenu(false), []);
  const [newVault, setNewVault] = useState(false);
  const closeNewVault = useCallback(() => setNewVault(false), []);
  const colors = useVaultColors();
  const newButton = useRef<HTMLButtonElement>(null);
  const touch = useMediaQuery(TOUCH);
  const narrow = useMediaQuery(NARROW);
  // Un élément protégé (`reprompt`) : le mot de passe maître avant d'en
  // montrer, copier ou modifier les secrets ; `unlocks` fait redessiner une
  // fois qu'il est donné.
  const ask = useReprompt();
  const [, setUnlocks] = useState(0);
  // Le menu « Nouveau » se referme à Échap, et rend le focus à son bouton.
  useEffect(() => {
    if (!newMenu) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      setNewMenu(false);
      newButton.current?.focus();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [newMenu]);
  const [stale, setStale] = useState(false);
  const [naming, setNaming] = useState<FolderNaming | null>(null);
  // ─── Multisélection (`BulkBar`) ──────────────────────────────────────────
  const [picked, setPicked] = useState<Set<string>>(new Set());
  /** Le mode sélection demandé (bouton) : les cases restent même à vide. */
  const [picking, setPicking] = useState(false);
  const [pickable, setPickable] = useState<string[]>([]);
  const selecting = picking || picked.size > 0;
  const onPick = useCallback((ids: string[], how: "toggle" | "add" | "remove") => {
    setPicked((prev) => {
      const next = new Set(prev);
      for (const id of ids) {
        if (how === "remove" || (how === "toggle" && next.has(id))) next.delete(id);
        else next.add(id);
      }
      return next;
    });
  }, []);
  const clearPicks = useCallback(() => { setPicked(new Set()); setPicking(false); }, []);
  /** Le menu « + » d'un dossier, posé à l'endroit du bouton. */
  const [folderMenu, setFolderMenu] = useState<{ folderId: string; x: number; y: number } | null>(null);
  const slow = useDelayed(loading);
  const writable = canWrite(vault.role) && problems.length === 0;
  const [rights, setRights] = useState<VaultRights>(NO_RIGHTS);
  /** Modifier cet élément : le rôle et les droits de l'élément (un lecteur
   * peut en avoir reçu, un éditeur se l'être vu retirer). */
  const canEdit = (id: string) => problems.length === 0 && !emergency && canWriteItem(vault.role, ctx.session.user.id, rights, id);
  // La colonne de la liste se redimensionne, comme les panneaux de Guiterm.
  const list = usePersistedPane("vault-list", { initial: 380, min: 300, max: 720, axis: "horizontal", mode: "px" });
  const editingRef = useRef(false);
  editingRef.current = mode.kind !== "view";
  // `vault` et `ctx` changent d'identité à chaque `/sync` ou notification :
  // `load` les lit par référence pour ne pas recharger les items à chaque
  // fois — seulement au montage et quand le serveur le dit (`tick`).
  const vaultRef = useRef(vault);
  vaultRef.current = vault;
  const ctxRef = useRef(ctx);
  ctxRef.current = ctx;
  /** Le nom de chaque élément lu depuis l'ouverture : un élément que le
   * serveur ne sert plus (« retenu ») garde ainsi le sien dans l'alerte. */
  const names = useRef(new Map<string, string>());
  const nameOf = useCallback((id: string) => names.current.get(id), []);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const page = await loadItems(vaultRef.current);
      for (const it of page.items) if (it.ok) names.current.set(it.id, payloadName(it.payload));
      setItems(page.items);
      setProblems(page.problems);
      putVaultItems(vaultRef.current.id, page.revision, page.items);
      // Les droits par élément d'un vault partagé (`docs/DROITS.md`).
      const v = vaultRef.current;
      if (v.kind === "shared" && !v.emergency && supports("vaultRules") && !ctxRef.current.session.offline) {
        setRights(await loadRights(v).catch(() => NO_RIGHTS));
        // Un admin pose les clés qui manquent aux lecteurs d'éléments
        // restreints (nouvel admin, nouveau membre d'un groupe lecteur).
        if (canManage(v.role)) void api.members(v.id).then((m) => repairItemKeys(ctxRef.current.session, v, m)).catch(() => undefined);
      }
    } catch (e) {
      ctxRef.current.error(errorMessage(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { void load(); }, [load]);
  // Les icônes des sites qui manquent (si on l'a permis sur cet appareil) :
  // en fond, après chaque lecture ; rien à refaire quand tout est là.
  useEffect(() => {
    if (!items || !localSiteIcons.enabled() || !canWrite(vault.role) || emergency || ctx.session.offline || problems.length) return;
    const targets = items.filter((i): i is DecodedItem & { ok: true } => i.ok && i.payload.kind === "login").map((item) => ({ vault, item }));
    void siteIconSource().then((source) => source && fillMissingIcons(targets, source, localSiteIcons.tried)).then((n) => { if (n) void load(); });
  }, [items]); // eslint-disable-line react-hooks/exhaustive-deps

  // Le serveur dit que le vault a changé : on recharge, sauf au milieu d'une
  // saisie — on le signale alors, et le verrou de révision fera le reste.
  const tick = ctx.vaultTicks[vault.id] ?? 0;
  useEffect(() => {
    if (tick === 0) return;
    if (editingRef.current) setStale(true);
    else void load();
  }, [tick, load]);

  const index = useMemo(() => indexItems(items ?? []), [items]);
  // Les références `{REF:…}` (`lib/references.ts`) : la liste, la fiche, les
  // copies et la saisie automatique se servent de l'élément résolu
  // (`used`) ; le formulaire et les écritures, de l'élément tel quel.
  const resolved = useMemo(() => resolveAll((items ?? []).flatMap((i) => (i.ok ? [i.payload] : []))), [items]);
  const used = (p: Payload) => forUse(resolved, p);
  const entities = useMemo(() => toEntities((items ?? []).map((i) => (i.ok && resolved.has(i.payload) ? { ...i, payload: forUse(resolved, i.payload) } : i))), [items, resolved]);
  const counts = useMemo(() => {
    const c: Partial<Record<Filter, number>> = { all: entities.length, favorites: entities.filter((e) => e.favorite).length };
    for (const e of entities) c[e.kind] = (c[e.kind] ?? 0) + 1;
    return c;
  }, [entities]);
  // Filtrer par type garde les dossiers qui mènent à quelque chose, pas les
  // autres.
  const filtered = useMemo(() => {
    if (filter === "all") return entities;
    if (filter === "group") return entities.filter((e) => e.kind === "group");
    if (filter === "favorites") return filterEntities(entities, (e) => !!e.favorite);
    return filterEntities(entities, (e) => e.kind === filter);
  }, [entities, filter]);
  const current = selected ? items?.find((i) => i.id === selected) ?? null : null;
  const alerts = useMemo(() => {
    const out = new Map<string, string>();
    for (const p of problems) {
      const id = problemItem(p);
      if (id) out.set(id, problemText(p, nameOf));
    }
    return out;
  }, [problems, nameOf]);

  const acceptProblems = async () => {
    try {
      await acceptIntegrity(vault);
      ctx.notify(canWrite(vault.role) && !emergency ? t("Manifeste réécrit d'après ce que sert le serveur.") : t("Pris acte."));
    } catch (e) {
      ctx.error(errorMessage(e));
    }
    await load();
  };

  const leaveEdit = async (payload: Payload, message: string) => {
    // Un compte enregistré : ce qui le reprend suit (`lib/accounts.ts`).
    if (payload.kind === "account" && items) {
      const r = await syncLinked(vault, payload.account, items);
      if (r.done) message += " " + plural(r.done, "{0} élément relié mis à jour.", "{0} éléments reliés mis à jour.");
      if (r.failed.length) ctx.error(plural(r.failed.length, "{0} élément relié n'a pas pu être mis à jour : {1}", "{0} éléments reliés n'ont pas pu être mis à jour : {1}", r.failed.map((f) => f.name).join(", ")));
    }
    ctx.notify(message);
    setMode({ kind: "view" });
    setStale(false);
    await load();
    setSelected(payloadIdOf(payload));
  };

  // Enregistrer une modification refusée parce que l'élément a changé
  // entre-temps : la fusion plutôt qu'un rechargement qui perdrait la saisie.
  const merging = useMerge({
    vault,
    index,
    write: async (p, revision) => {
      await putPayload(vault, p, revision);
    },
    done: leaveEdit,
    discard: () => {
      setMode({ kind: "view" });
      setStale(false);
      void load();
    },
  });

  const save = async (payload: Payload, baseRevision?: number) => {
    try {
      await putPayload(vault, payload, baseRevision);
    } catch (e) {
      if (e instanceof RevisionConflict) {
        if (baseRevision !== undefined && current?.ok && merging.offer(current.payload, payload, e)) return;
        await load();
      }
      throw e;
    }
    await leaveEdit(payload, t("« {0} » enregistré.", payloadName(payload)));
  };

  const remove = async () => {
    if (!current) return;
    setConfirmDelete(false);
    try {
      await deleteItem(vault, current.id);
      ctx.notify(t("Élément supprimé."));
      setSelected(null);
      await load();
    } catch (e) {
      ctx.error(errorMessage(e));
    }
  };

  const doMove = async () => {
    if (!current || !current.ok || !moveTo) return;
    const dest = moveTo;
    setMoveTo(null);
    try {
      await moveItem(vault, dest, current);
      ctx.notify(t("« {0} » déplacé vers « {1} ».", payloadName(current.payload), dest.name));
      setSelected(null);
      await load();
    } catch (e) {
      ctx.error(errorMessage(e));
    }
  };

  /** Une copie dans un autre vault (id neuf, sans pièces jointes ; un
   * identifiant y est détaché de son compte, qui reste ici). */
  const doCopy = async () => {
    if (!current?.ok || !copyTo) return;
    const dest = copyTo;
    setCopyTo(null);
    try {
      await putPayload(dest, copiesFor([current.payload])[0]);
      ctx.notify(t("« {0} » copié vers « {1} ».", payloadName(current.payload), dest.name));
    } catch (e) {
      ctx.error(errorMessage(e));
    }
  };

  const toggleFavorite = async () => {
    if (!current?.ok) return;
    // La valeur voulue, d'après ce qu'on voyait : rejouée telle quelle si
    // l'élément a changé entre-temps (`changeItem`), jamais un « inverser »
    // qui déferait une épingle posée ailleurs.
    const favorite = payloadEntity(current.payload).favorite ? undefined : true;
    const edit = (p: Payload): Payload | null => (isSecret(p) ? withEntity(p, (e) => ({ ...e, favorite })) : null);
    try {
      await changeItem(vault, current, edit);
    } catch (e) {
      ctx.error(errorMessage(e));
    }
    await load();
  };

  /** Copier l'utilisateur ou le mot de passe depuis la liste, sans ouvrir. */
  const rowActions = (entity: GuiVaultEntity) => {
    const it = index.byId.get(entity.id);
    if (!it) return null;
    const p = used(it.payload);
    if (p.kind !== "login") return null;
    const l = p.login;
    const copy = (label: string, value: string, guarded = false) => async () => {
      if (guarded && !(await ask(p))) return;
      const ok = await copyText(value);
      if (ok) ctx.notify(t("{0} copié.", label));
    };
    return (
      <>
        {l.username && <button onClick={copy(t("Utilisateur"), l.username)} className="btn btn-ghost btn-sm" title={t("Copier l'utilisateur")} aria-label={t("Copier l'utilisateur")}>{t("U")}</button>}
        {l.password && <button onClick={copy(t("Mot de passe"), l.password, true)} className="btn btn-ghost btn-sm btn-icon" title={t("Copier le mot de passe")} aria-label={t("Copier le mot de passe")}><IconCopy size={11} /></button>}
      </>
    );
  };

  // ─── Dossiers, comme dans le panneau des hôtes de Guiterm ──────────────

  /** Deux dossiers de même nom au même niveau : refusé, comme Guiterm. */
  const nameTaken = (name: string, parentId: string | null, except?: string) =>
    index.groups.some((g) => g.id !== except && (g.parentId ?? null) === parentId && g.name.toLowerCase() === name.toLowerCase());

  const submitFolderName = async (name: string) => {
    const n = naming;
    setNaming(null);
    if (!n) return;
    try {
      if (n.mode === "create") {
        if (nameTaken(name, n.parentId)) return ctx.error(t("Un dossier « {0} » existe déjà à ce niveau.", name));
        await putPayload(vault, { kind: "group", group: { id: uuid(), name, parentId: n.parentId, color: null } });
        ctx.notify(t("Dossier « {0} » créé.", name));
      } else {
        const it = index.byId.get(n.id);
        if (!it || it.payload.kind !== "group") return;
        const g = it.payload.group;
        if (nameTaken(name, g.parentId ?? null, g.id)) return ctx.error(t("Un dossier « {0} » existe déjà à ce niveau.", name));
        await putPayload(vault, { kind: "group", group: { ...g, name } }, it.revision);
        ctx.notify(t("Dossier renommé en « {0} ».", name));
      }
    } catch (e) {
      ctx.error(errorMessage(e));
    }
    await load();
  };

  /** Glisser-déposer : l'élément change de dossier, rien d'autre. */
  const moveToFolder = async (id: string, folderId: string | null) => {
    const it = index.byId.get(id);
    if (!it) return;
    const next = withParent(it.payload, folderId);
    if (!next) return;
    if (next.kind === "group" && nameTaken(next.group.name, folderId, id)) return ctx.error(t("Un dossier « {0} » existe déjà à cet endroit.", next.group.name));
    try {
      await changeItem(vault, it, (p) => withParent(p, folderId));
      const dest = folderId ? index.groups.find((g) => g.id === folderId)?.name : null;
      ctx.notify(t("« {0} » rangé {1}.", payloadName(next), dest ? t("dans « {0} »", dest) : t("à la racine")));
    } catch (e) {
      ctx.error(errorMessage(e));
    }
    await load();
  };

  const folderActions = (folder: GuiVaultEntity) => (
    <>
      <button onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); setFolderMenu({ folderId: folder.id, x: r.right, y: r.bottom }); }} className="btn btn-ghost btn-sm btn-icon" title={t("Nouvel élément dans ce dossier")} aria-label={t("Nouvel élément dans {0}", folder.name)}><IconPlus size={12} /></button>
      <button onClick={() => setNaming({ mode: "create", parentId: folder.id })} className="btn btn-ghost btn-sm btn-icon" title={t("Nouveau sous-dossier")} aria-label={t("Nouveau sous-dossier dans {0}", folder.name)}><IconFolder size={12} /></button>
      <button onClick={() => setNaming({ mode: "rename", id: folder.id })} className="btn btn-ghost btn-sm btn-icon" title={t("Renommer")} aria-label={t("Renommer {0}", folder.name)}><IconEdit size={12} /></button>
      <button onClick={() => { setSelected(folder.id); setMode({ kind: "view" }); }} className={`btn btn-ghost btn-sm ${selected === folder.id ? "btn-toggled" : ""}`} title={t("Ouvrir le dossier : icône, couleur, suppression")}>{t("ouvrir")}</button>
    </>
  );

  /** Une icône importée depuis le sélecteur d'un hôte ou d'un dossier :
   * un item de plus, et l'index se recharge pour que le sélecteur la voie. */
  const addIcon = async (icon: CustomIcon) => {
    await putPayload(vault, { kind: "icon", icon });
    await load();
  };

  const otherWritable = ctx.session.vaults.filter((v) => v.id !== vault.id && canWrite(v.role));
  const selectedGroupId = current?.ok && current.payload.kind === "group" ? current.id : current?.ok && "groupId" in payloadEntity(current.payload) ? (payloadEntity(current.payload).groupId as string | null) : null;
  const isSecretItem = current?.ok && isSecret(current.payload);
  const itemWritable = !!current && canEdit(current.id);
  const manage = canManage(vault.role) && !emergency && problems.length === 0;
  const [rightsOpen, setRightsOpen] = useState(false);
  const closeRights = useCallback(() => setRightsOpen(false), []);

  // ─── Clavier (« ? » pour la liste) ───────────────────────────────────────
  const shortcutsRef = useRef<(e: KeyboardEvent) => void>(() => {});
  shortcutsRef.current = (e: KeyboardEvent) => {
    if (!plainShortcut(e)) return;
    if (e.key === "Escape" && selecting) { e.preventDefault(); clearPicks(); return; }
    if (e.key === "/") { e.preventDefault(); filterRef.current?.focus(); return; }
    if (e.key === "?") { e.preventDefault(); setHelp(true); return; }
    if (mode.kind !== "view" || !current?.ok) return;
    const payload = used(current.payload);
    const copy = (what: { label: string; value: string } | null, guarded = false) => {
      if (!what) return;
      e.preventDefault();
      void (guarded ? ask(payload) : Promise.resolve(true)).then((go) => go && copyText(what.value).then((ok) => ok && ctx.notify(t("{0} copié.", what.label))));
    };
    const guarded = (fn: () => void) => { e.preventDefault(); void ask(payload).then((go) => go && fn()); };
    switch (e.key) {
      case "c": copy(primarySecret(payload), true); break;
      case "u": copy(primaryUser(payload)); break;
      case "h": if (!emergency) guarded(() => setHistory(true)); break;
      case "e": if (current && canEdit(current.id)) guarded(() => setMode({ kind: "edit" })); break;
      case "f": if (current && canEdit(current.id) && isSecretItem) { e.preventDefault(); void toggleFavorite(); } break;
      case "Delete": if (current && canEdit(current.id)) { e.preventDefault(); setConfirmDelete(true); } break;
    }
  };
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => shortcutsRef.current(e);
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const entity = current?.ok ? entities.find((e) => e.id === current.id) : undefined;
  const filterLabel = (f: Filter) => (f === "all" ? t("Tous les types") : f === "favorites" ? t("Favoris") : capitalize(KIND_LABELS_PLURAL[f]));
  const copyValue = (what: { label: string; value: string } | null) => {
    if (!what) return;
    void copyText(what.value).then((ok) => (ok ? ctx.notify(t("{0} copié.", what.label)) : ctx.error(t("Copie refusée par le navigateur."))));
  };
  /** `fn` après le mot de passe maître si l'élément ouvert est protégé. */
  const guard = (fn: () => void) => void ask(current?.ok ? used(current.payload) : null).then((go) => go && fn());
  // Un formulaire pré-rempli demandé d'ailleurs (« Enregistrer dans
  // GuiVault ? » d'Android) : un nouvel élément, ou la modification d'un
  // existant — protégé, après le mot de passe maître.
  const requested = usePendingDraft();
  useEffect(() => {
    if (!items || !requested || requested.vaultId !== vault.id || !canWrite(vault.role)) return;
    // Une modification attend que la route soit sur l'élément : le
    // changement de route remettrait sinon la page en lecture.
    if (requested.itemId && requested.itemId !== itemId) return;
    const p = takeDraft(vault.id);
    if (!p) return;
    if (!p.itemId) {
      setMode({ kind: "new", itemKind: p.draft.kind as ItemKind, draft: p.draft });
      return;
    }
    const target = items.find((i) => i.id === p.itemId);
    if (!target?.ok) return;
    setSelected(target.id);
    void ask(target.payload).then((go) => go && setMode({ kind: "edit", draft: p.draft }));
  }, [items, requested, vault.id, vault.role, itemId]); // eslint-disable-line react-hooks/exhaustive-deps
  const locked = !!current?.ok && needsReprompt(used(current.payload));
  const copyTotp = (secret: string) => {
    const params = parseTotp(secret);
    if (!params) return ctx.error(t("Secret TOTP illisible."));
    void totpCode(params).then((code) => copyValue({ label: t("Code 2FA"), value: code }));
  };

  const vaultMenu = (
    <Dropdown
      label={t("Le vault")}
      className="w-60"
      trigger={({ open, toggle }) => <button onClick={toggle} aria-expanded={open} aria-haspopup="menu" className="btn btn-ghost btn-icon" title={t("Le vault : couleur, corbeille, import, réglages")} aria-label={t("Actions du vault")}><IconDots size={16} /></button>}
    >
      {(close) => (
        <>
          <div className="px-3.5 pb-2 pt-1.5">
            <p className="mb-2 text-[12px] font-medium text-[var(--c-text-muted)]">{t("Couleur")}</p>
            <div className="flex flex-wrap gap-1.5">
              {VAULT_COLORS.map((c) => {
                const on = vaultColorName(vault.id, vault.kind === "personal", colors) === c;
                return <button key={c} onClick={() => setVaultColor(vault.id, c)} aria-pressed={on} title={ACCENT_COLORS[c].label} aria-label={t("Couleur {0}", ACCENT_COLORS[c].label)} className={`h-5 w-5 rounded-full ${on ? "ring-2 ring-[var(--c-text)] ring-offset-2 ring-offset-[var(--c-raised)]" : ""}`} style={{ background: ACCENT_COLORS[c].c500 }} />;
              })}
            </div>
          </div>
          <div className="menu-sep" />
          <button role="menuitem" className="menu-item" onClick={() => { close(); void load(); }}><IconRefresh size={14} /> {t("Recharger")}</button>
          <button role="menuitem" className="menu-item" onClick={() => { close(); setPicking(true); }}><IconCheck size={14} /> {t("Sélectionner plusieurs éléments")}</button>
          <button role="menuitem" className="menu-item" onClick={() => { close(); navigate({ page: "vault-tools", id: vault.id }); }}><IconTools size={14} /> {emergency ? t("Exporter") : t("Importer ou exporter")}</button>
          {!emergency && <button role="menuitem" className="menu-item" onClick={() => { close(); navigate({ page: "vault-trash", id: vault.id }); }}><IconTrash size={14} /> {t("Corbeille")}</button>}
          {!emergency && <button role="menuitem" className="menu-item" onClick={() => { close(); navigate({ page: "vault-settings", id: vault.id }); }}><IconSettings size={14} /> {t("Membres et réglages")}</button>}
          <button role="menuitem" className="menu-item" onClick={() => { close(); setHelp(true); }}><IconKeyboard size={14} /> {t("Raccourcis clavier")}</button>
        </>
      )}
    </Dropdown>
  );
  const sortMenu = (
    <Dropdown
      label={t("Trier")}
      className="w-52"
      trigger={({ open, toggle }) => <button onClick={toggle} aria-expanded={open} aria-haspopup="menu" className="btn btn-secondary btn-icon" title={t("Trier : {0}", SORT_LABELS[sort])} aria-label={t("Trier")}><IconSort size={15} /></button>}
    >
      {(close) => (Object.keys(SORT_LABELS) as SortMode[]).map((m) => (
        <button key={m} role="menuitemradio" aria-checked={sort === m} data-active={sort === m ? "true" : undefined} onClick={() => { setSort(m); close(); }} className="menu-item">
          <span className="flex-1">{SORT_LABELS[m]}</span>
          {sort === m && <IconCheck size={14} />}
        </button>
      ))}
    </Dropdown>
  );
  const kindsMenu = (
    <div className="flex flex-col py-1">
      {NEW_KINDS.map((k, i) => {
        if (k === "sep") return <div key={i} className="menu-sep" />;
        const Icon = KIND_ICONS[k];
        return (
          <button key={k} role="menuitem" onClick={() => { setNewMenu(false); if (k === "group") { setQuery(""); setFilter("all"); setNaming({ mode: "create", parentId: selectedGroupId }); } else setMode({ kind: "new", itemKind: k }); }} className="menu-item">
            <Icon size={14} /> {capitalize(KIND_LABELS[k])}
          </button>
        );
      })}
    </div>
  );

  return (
    <div className="flex h-full min-h-0 flex-col">
      <IntegrityBanner name={vault.name} problems={problems} canFix={canWrite(vault.role) && !emergency} nameOf={nameOf} onAccept={acceptProblems} />

      <div className="flex min-h-0 flex-1 flex-col min-[1100px]:flex-row">
        <section
          aria-label={t("Éléments du vault")}
          style={{ "--list-w": `${list.value}px` } as React.CSSProperties}
          className={`m-enter relative flex min-h-0 flex-col bg-[var(--c-bg)] min-[1100px]:w-[var(--list-w)] min-[1100px]:shrink-0 ${mode.kind !== "view" || current ? "max-[1099.98px]:hidden" : "max-[1099.98px]:flex-1"}`}
        >
          {narrow && (
            <header className="shrink-0">
              {/* Mobile (maquette `MCoffre`) : le nom du vault ouvre la liste
                  des vaults ; « + » flottant pour créer. */}
              <div className="m-head">
                <Dropdown
                  label={t("Coffres")}
                  align="left"
                  className="w-72"
                  wrapperClassName="flex min-w-0 flex-1"
                  trigger={({ open, toggle }) => (
                    <button onClick={toggle} aria-expanded={open} aria-haspopup="menu" className="flex min-w-0 max-w-full items-center gap-2 text-left">
                      <span className="vdot h-2.5 w-2.5 shrink-0" style={{ background: vaultColor(vault.id, vault.kind === "personal", colors) }} />
                      <span className="m-title min-w-0 truncate">{vault.name}</span>
                      <IconChevronDown size={18} className="shrink-0 text-[var(--c-text-muted)]" />
                    </button>
                  )}
                >
                  {(close) => (
                    <>
                      {[...ctx.session.vaults, ...ctx.session.emergencyVaults].map((v) => (
                        <button key={v.id} role="menuitemradio" aria-checked={v.id === vault.id} data-active={v.id === vault.id ? "true" : undefined} onClick={() => { close(); navigate({ page: "vault", id: v.id }); }} className="menu-item">
                          <span className="vdot" style={{ background: vaultColor(v.id, v.kind === "personal", colors) }} />
                          <span className="min-w-0 flex-1 truncate">{v.name}</span>
                        </button>
                      ))}
                      <div className="menu-sep" />
                      <button role="menuitem" onClick={() => { close(); setNewVault(true); }} className="menu-item">
                        <IconPlus size={14} /> {ctx.session.local ? t("Nouveau vault") : t("Nouveau vault partagé")}
                      </button>
                    </>
                  )}
                </Dropdown>
                <BubbleButton ctx={ctx} />
                {sortMenu}
                {vaultMenu}
              </div>
              <div className="flex flex-col gap-3 px-4 pb-2.5">
                <label className="m-search">
                  <IconSearch size={18} />
                  <input type="search" value={query} onChange={(e) => setQuery(e.target.value)} placeholder={t("Filtrer ce coffre")} aria-label={t("Filtrer ce vault")} />
                </label>
                {entities.length > 0 && (
                  <div className="m-chips" role="tablist" aria-label={t("Type d'élément")}>
                    {FILTERS.filter((f) => f === "all" || (counts[f] ?? 0) > 0).map((f) => (
                      <button key={f} role="tab" aria-selected={filter === f} onClick={() => setFilter(f)} className="m-chip">
                        {f === "all" ? t("Tout") : filterLabel(f)}{f === "all" && <span className="opacity-70">{counts.all}</span>}
                      </button>
                    ))}
                  </div>
                )}
              </div>
            </header>
          )}
          <header className="shrink-0 space-y-3 px-4 pb-3 pt-[18px] max-md:hidden">
            <div className="flex min-w-0 items-center gap-2">
              <span className="vdot h-2.5 w-2.5" style={{ background: vaultColor(vault.id, vault.kind === "personal", colors) }} />
              <h1 className="min-w-0 truncate text-[18px] font-semibold tracking-[-0.015em] text-[var(--c-text)]" title={vault.name}>{vault.name}</h1>
              <span className="shrink-0 whitespace-nowrap text-[12.5px] text-[var(--c-text-muted)]" title={t("Révision {0}", vault.revision)}>{items ? plural(entities.filter((e) => e.kind !== "group" && e.kind !== "icon").length, "{0} élément", "{0} éléments") : ""}</span>
              <span className="flex-1" />
              {vaultMenu}
              {writable && (
                <div className="relative">
                  <button ref={newButton} onClick={() => setNewMenu((m) => !m)} className="btn btn-primary" aria-haspopup="menu" aria-expanded={newMenu}><IconPlus size={14} /> {t("Nouveau")}</button>
                  {newMenu && (
                    <>
                      <div className="fixed inset-0 z-10" onClick={() => setNewMenu(false)} />
                      <div className="popover absolute right-0 z-20 mt-1.5 w-52" role="menu" aria-label={t("Nouvel élément")}>{kindsMenu}</div>
                    </>
                  )}
                </div>
              )}
            </div>
            {(emergency || vault.kind !== "personal" || (vault.keyFrom.kind === "member" && !pinnedEmailFor(vault.keyFrom.fingerprint))) && (
              <div className="flex flex-wrap items-center gap-1.5">
                {emergency ? (
                  <span className="tag tag-accent max-w-full truncate" title={t("Confié par {0} par l'accès d'urgence : lecture seule", emergency.grantor)}>{t("Confié par")} {emergency.grantor}</span>
                ) : vault.kind !== "personal" && (
                  <span className="tag" title={ROLE_HINTS[vault.role]}>{capitalize(ROLE_LABELS[vault.role])}</span>
                )}
                {vault.keyFrom.kind === "member" && !pinnedEmailFor(vault.keyFrom.fingerprint) && (
                  <button
                    type="button"
                    onClick={() => navigate({ page: "vault-settings", id: vault.id })}
                    className="tag tag-warn"
                    title={t("La clé de ce vault vous a été remise par quelqu'un dont vous n'avez pas vérifié l'empreinte — voir les réglages du vault")}
                  >
                    {t("Clé non vérifiée")}
                  </button>
                )}
              </div>
            )}
            <div className="flex min-w-0 items-center gap-2">
              <label className="flex h-9 min-w-0 flex-1 items-center gap-2 rounded-[9px] border border-[var(--c-border)] bg-[var(--c-surface)] px-2.5 text-[var(--c-text-muted)] focus-within:border-[var(--c-accent)]">
                <IconSearch size={14} />
                <input ref={filterRef} value={query} onChange={(e) => setQuery(e.target.value)} onKeyDown={(e) => { if (e.key === "Escape") { e.currentTarget.blur(); if (query) setQuery(""); } }} placeholder={t("Filtrer ce vault")} aria-label={t("Filtrer ce vault")} className="min-w-0 flex-1 bg-transparent text-[13.5px] text-[var(--c-text)] outline-none placeholder:text-[var(--c-text-muted)] focus-visible:outline-none" />
                {!touch && !query && <span className="kbd">/</span>}
              </label>
              {entities.length > 0 && (
                <Dropdown
                  label={t("Type d'élément")}
                  className="w-56"
                  trigger={({ open, toggle }) => (
                    <button onClick={toggle} aria-expanded={open} aria-haspopup="menu" className={`btn max-w-[9.5rem] ${filter === "all" ? "btn-secondary" : "btn-toggled"}`} title={t("Type d'élément")}>
                      <span className="truncate">{filterLabel(filter)}</span><IconChevronDown size={12} />
                    </button>
                  )}
                >
                  {(close) => FILTERS.filter((f) => f === "all" || (counts[f] ?? 0) > 0).map((f) => (
                    <button key={f} role="menuitemradio" aria-checked={filter === f} data-active={filter === f ? "true" : undefined} onClick={() => { setFilter(f); close(); }} className="menu-item">
                      <span className="min-w-0 flex-1 truncate">{filterLabel(f)}</span>
                      <span className="text-[12px] tabular-nums text-[var(--c-text-muted)]">{counts[f]}</span>
                    </button>
                  ))}
                </Dropdown>
              )}
              {sortMenu}
              <button onClick={() => (selecting ? clearPicks() : setPicking(true))} aria-pressed={selecting} className={`btn btn-icon shrink-0 ${selecting ? "btn-toggled" : "btn-secondary"}`} title={t("Sélectionner plusieurs éléments (ou Ctrl+clic, Maj+clic)")} aria-label={t("Sélectionner plusieurs éléments")}><IconCheck size={15} /></button>
              {writable && (
                <button onClick={() => { setQuery(""); setFilter("all"); setNaming({ mode: "create", parentId: null }); }} className="btn btn-secondary btn-icon shrink-0 max-sm:hidden" title={t("Nouveau dossier (à la racine ; le bouton d'un dossier en crée un dedans)")} aria-label={t("Nouveau dossier")}><IconFolderPlus size={15} /></button>
              )}
            </div>
          </header>
          {selecting && items && (
            <BulkBar
              ctx={ctx}
              vault={vault}
              index={index}
              picked={items.filter((i) => picked.has(i.id))}
              visibleCount={pickable.length}
              writable={writable && !emergency}
              otherVaults={otherWritable}
              onAll={() => setPicked(new Set(pickable))}
              onClear={clearPicks}
              onChanged={async () => { clearPicks(); setSelected(null); await load(); }}
            />
          )}
          <div className="m-tree sidebar-scroll -mx-1 min-h-0 flex-1 overflow-y-auto px-3 pb-4 max-md:mx-0 max-md:px-2 max-md:pb-24">
            {items === null ? (slow ? <Loading /> : null) : (
              <ItemTree
                entities={filtered}
                customIcons={index.icons}
                query={query}
                selected={selected}
                onSelect={(id) => { setSelected(id); setMode({ kind: "view" }); }}
                rowActions={rowActions}
                sort={sort}
                keyboard={mode.kind === "view"}
                alerts={alerts}
                picked={picked}
                picking={selecting}
                onPick={onPick}
                onPickable={setPickable}
                emptyMessage={writable ? t("Ce vault est vide.") : t("Rien ici pour l'instant.")}
                {...(writable && sort === "name" ? { folderActions, naming, onName: (n: string) => void submitFolderName(n), onNameCancel: () => setNaming(null), onMove: (id: string, folderId: string | null) => void moveToFolder(id, folderId) } : {})}
              />
            )}
          </div>
          {narrow && writable && (
            <button onClick={() => setNewMenu(true)} className="m-fab" aria-label={t("Nouvel élément")} title={t("Nouvel élément")}><IconPlus size={24} /></button>
          )}
        </section>
        {newVault && <NewVaultDialog ctx={ctx} onClose={closeNewVault} />}
        {narrow && newMenu && <Modal title={t("Nouvel élément")} onClose={closeNewMenu}><div role="menu" aria-label={t("Nouvel élément")} className="-mx-3">{kindsMenu}</div></Modal>}

        <div className="hidden min-[1100px]:contents"><PaneHandle onMouseDown={list.onMouseDown} /></div>
        <section data-noswipe className={`m-push flex min-h-0 flex-1 flex-col border-l border-[var(--c-border)] max-[1099.98px]:border-l-0 ${mode.kind === "view" && !current ? "max-[1099.98px]:hidden" : ""} ${list.isDragging ? "pointer-events-none select-none" : ""}`}>
          {stale && mode.kind !== "view" && (
            <p className="callout callout-warn m-4 mb-0">{t("Ce vault a changé entre-temps : l'enregistrement proposera de fusionner.")}</p>
          )}
          {mode.kind === "new" && (
            <ItemForm key={`${mode.itemKind}-${mode.groupId ?? ""}-${mode.draft ? payloadEntity(mode.draft).id : ""}`} kind={mode.itemKind} draft={mode.draft} index={index} defaultGroupId={mode.groupId !== undefined ? mode.groupId : selectedGroupId} onSave={(p) => save(p)} onCancel={() => setMode({ kind: "view" })} onAddIcon={addIcon} />
          )}
          {mode.kind === "edit" && current?.ok && (
            <ItemForm kind={current.payload.kind} initial={current.payload} draft={mode.draft} index={index} onSave={(p) => save(p, current.revision)} onCancel={() => setMode({ kind: "view" })} onAddIcon={addIcon} />
          )}
          {mode.kind === "view" && !current && (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center max-md:hidden">
              {items && items.length > 0 && (
                <>
                  <span className="flex h-11 w-11 items-center justify-center rounded-xl border border-dashed border-[var(--c-border-strong)] text-[var(--c-text-muted)]"><IconVault size={20} /></span>
                  <p className="text-[13.5px] text-[var(--c-text-muted)]">{t("Choisissez un élément.")}</p>
                  {!touch && <p className="flex items-center gap-1.5 text-[12.5px] text-[var(--c-text-faint)]"><span className="kbd">/</span> {t("filtrer")} <span className="kbd">?</span> {t("raccourcis")}</p>}
                </>
              )}
            </div>
          )}
          {mode.kind === "view" && current && (
            <>
              <div className="flex min-h-[52px] shrink-0 flex-wrap items-center gap-2 border-b border-[var(--c-border)] px-5 py-2 max-md:px-3 max-md:pt-[calc(0.5rem+var(--inset-top))]">
                <button onClick={() => setSelected(null)} className="btn btn-ghost btn-sm min-[1100px]:hidden max-md:-ml-1 max-md:h-11 max-md:w-11 max-md:px-0" aria-label={t("Retour à la liste")}><IconChevronRight size={14} className="rotate-180 max-md:h-5 max-md:w-5" /><span className="max-md:hidden">{t("Liste")}</span></button>
                <div className="flex min-w-0 flex-1 items-center gap-2 text-[13px] text-[var(--c-text-muted)] max-md:text-[14px]">
                  <span className="truncate">{vault.name}</span>
                  {entity?.path && <><IconChevronRight size={12} className="shrink-0 text-[var(--c-text-faint)]" /><span className="truncate">{entity.path}</span></>}
                </div>
                {current.ok && current.payload.kind === "login" && autoTypeBridge() && (() => {
                  const p = used(current.payload);
                  if (p.kind !== "login") return null;
                  const login = p.login;
                  return (
                    <button onClick={() => guard(() => void performAutoType(login).catch((e) => ctx.error(t("Saisie automatique : {0}", errorMessage(e)))))} disabled={login.autoType?.enabled === false} className="btn btn-ghost btn-icon" title={login.autoType?.enabled === false ? t("Saisie automatique désactivée pour cet identifiant") : t("Saisie automatique : GuiVault se réduit et le tape dans la fenêtre d'avant")} aria-label={t("Saisie automatique")}><IconKeyboard size={15} /></button>
                  );
                })()}
                {!emergency && isSecretItem && supports("createSend") && (
                  <button onClick={() => guard(() => setSharing(true))} className="btn btn-secondary" title={t("Partager par lien : une copie chiffrée, qui expire")}><IconLink size={14} /> <span className="max-sm:hidden">{t("Partager")}</span></button>
                )}
                {itemWritable && current.ok && <button onClick={() => guard(() => setMode({ kind: "edit" }))} className="btn btn-secondary"><IconEdit size={14} /> <span className="max-sm:hidden">{t("Modifier")}</span></button>}
                <Dropdown
                  label={t("Plus d'actions")}
                  className="w-60"
                  trigger={({ open, toggle }) => <button onClick={toggle} aria-expanded={open} aria-haspopup="menu" className="btn btn-ghost btn-icon" title={t("Plus d'actions")} aria-label={t("Plus d'actions")}><IconDots size={16} /></button>}
                >
                  {(close) => (
                    <>
                      {!emergency && <button role="menuitem" className="menu-item" onClick={() => { close(); guard(() => setHistory(true)); }}><IconHistory size={14} /> {t("Historique")}<span className="flex-1" />{!touch && <span className="kbd">{t("H")}</span>}</button>}
                      {writable && current.ok && current.payload.kind !== "group" && (
                        <button role="menuitem" className="menu-item" onClick={() => { close(); const p = current.payload; guard(() => setMode({ kind: "new", itemKind: p.kind, draft: duplicateOf(p) })); }}><IconCopy size={14} /> {t("Dupliquer")}</button>
                      )}
                      {itemWritable && current.ok && otherWritable.map((v) => (
                        <button key={v.id} role="menuitem" className="menu-item" onClick={() => { close(); setMoveTo(v); }}>
                          <span className="vdot" style={{ background: vaultColor(v.id, v.kind === "personal", colors) }} />
                          <span className="min-w-0 flex-1 truncate">{t("Déplacer vers")} {v.name}</span>
                        </button>
                      ))}
                      {current.ok && current.payload.kind !== "group" && otherWritable.map((v) => (
                        <button key={`copy-${v.id}`} role="menuitem" className="menu-item" onClick={() => { close(); setCopyTo(v); }}>
                          <IconCopy size={14} />
                          <span className="min-w-0 flex-1 truncate">{t("Copier vers")} {v.name}</span>
                        </button>
                      ))}
                      {manage && current.ok && vault.kind === "shared" && supports("vaultRules") && (
                        <button role="menuitem" className="menu-item" onClick={() => { close(); setRightsOpen(true); }}><IconUsers size={14} /> {t("Droits…")}</button>
                      )}
                      {itemWritable && <><div className="menu-sep" /><button role="menuitem" className="menu-item text-[var(--c-danger-text)]" onClick={() => { close(); setConfirmDelete(true); }}><IconTrash size={14} /> {t("Supprimer")}<span className="flex-1" />{!touch && <span className="kbd">{t("Suppr")}</span>}</button></>}
                    </>
                  )}
                </Dropdown>
              </div>
              <div className="sidebar-scroll min-h-0 flex-1 overflow-y-auto px-8 pb-10 pt-7 max-md:px-4 max-md:pt-5">
                <div className="flex max-w-[1180px] flex-col gap-6">
                  {alerts.has(current.id) && <p className="callout callout-danger">{capitalize(alerts.get(current.id)!)} {t(": ne vous y fiez pas avant de l'avoir vérifié.")}</p>}
                  {current.ok && items && <AccountCallout vault={vault} item={current} items={items} accounts={index.accounts} writable={itemWritable && !ctx.session.offline} notify={ctx.notify} error={ctx.error} onChanged={() => void load()} />}
                  {current.ok ? (
                    <>
                      {/* Mobile (maquette `MFiche`) : centré, la tuile en grand. */}
                      <div className="flex min-w-0 items-center gap-4 max-md:flex-col max-md:gap-2.5 max-md:text-center">
                        {entity && <ItemTile entity={entity} customIcons={index.icons} size={narrow ? 72 : 56} />}
                        <div className="flex min-w-0 flex-1 flex-col gap-1 max-md:w-full max-md:items-center">
                          <div className="flex min-w-0 items-center gap-1.5 max-md:max-w-full">
                            <h2 className="min-w-0 truncate text-[24px] font-semibold tracking-[-0.02em] text-[var(--c-text)] max-md:line-clamp-2 max-md:whitespace-normal" title={payloadName(current.payload)}>{payloadName(current.payload) || t("(sans nom)")}</h2>
                            {itemWritable && isSecretItem && (() => {
                              const fav = !!(payloadEntity(current.payload).favorite);
                              return <button onClick={() => void toggleFavorite()} aria-pressed={fav} className="btn btn-ghost btn-icon shrink-0" style={{ color: fav ? "#f5c04a" : undefined }} title={fav ? t("Retirer des épinglés") : t("Épingler")} aria-label={fav ? t("Retirer des épinglés") : t("Épingler")}><IconStar size={17} filled={fav} /></button>;
                            })()}
                          </div>
                          <p className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5 text-[13px] text-[var(--c-text-muted)] max-md:justify-center max-md:text-[14px]">
                            {(() => {
                              const p = used(current.payload);
                              const uri = p.kind === "login" ? p.login.uris[0]?.uri : undefined;
                              return uri && <><a href={uri} target="_blank" rel="noopener noreferrer" className="max-w-[260px] truncate">{uriHost(uri)}</a><span>·</span></>;
                            })()}
                            <span>{capitalize(KIND_LABELS[current.payload.kind])}</span>{current.ok && current.restricted && <><span>·</span><span className="tag" title={t("Réservé à certains membres de ce vault, chiffré sous sa propre clé.")}>{t("lecture restreinte")}</span></>}{(rights.rules.get(current.id)?.length ?? 0) > 0 && <><span>·</span><span className="tag" title={itemWritable ? t("Des règles changent qui peut modifier cet élément.") : t("Les droits de cet élément ne vous permettent pas de le modifier.")}>{itemWritable ? t("droits particuliers") : t("lecture seule pour vous")}</span></>}
                            <span>·</span>
                            <span title={t("{0} · révision {1}", formatWhen(current.updatedAt), current.revision)}>{t("Modifié")} {formatAgo(current.updatedAt)}</span>
                          </p>
                        </div>
                      </div>
                      {locked ? (
                        <div className="card flex flex-wrap items-center gap-3 px-4 py-3.5">
                          <IconLock size={18} className="shrink-0 text-[var(--c-text-muted)]" />
                          <span className="min-w-0 flex-1 text-[13.5px]">{t("Protégé par le mot de passe maître")}</span>
                          <button onClick={() => void ask(used(current.payload)).then((ok) => ok && setUnlocks((n) => n + 1))} className="btn btn-primary">{t("Afficher")}</button>
                        </div>
                      ) : (<>
                      <ReferenceNotice unresolved={resolved.get(current.payload)?.unresolved} />
                      {(() => {
                        const p = used(current.payload);
                        const secret = primarySecret(p);
                        const user = primaryUser(p);
                        const totp = p.kind === "login" ? p.login.totp : null;
                        const site = p.kind === "login" ? p.login.uris[0]?.uri : null;
                        if (!secret && !user && !totp && !site) return null;
                        return (
                          <div className="flex flex-wrap gap-2 max-md:flex-nowrap">
                            {secret && <button onClick={() => copyValue(secret)} className="btn btn-primary btn-lg max-md:h-[50px] max-md:min-w-0 max-md:flex-1 max-md:rounded-[14px] max-md:text-[15px]"><IconCopy size={15} /> <span className="truncate">{t("Copier")} {withArticle(secret.label)}</span>{!touch && <span className="kbd">{t("C")}</span>}</button>}
                            {/* Mobile : l'utilisateur et le code se copient depuis leur ligne. */}
                            {user && <button onClick={() => copyValue(user)} className="btn btn-secondary btn-lg max-md:hidden"><IconCopy size={15} /> {t("Copier")} {withArticle(user.label)}</button>}
                            {totp && <button onClick={() => copyTotp(totp)} className="btn btn-secondary btn-lg max-md:hidden"><IconShieldClock size={15} /> {t("Copier le code 2FA")}</button>}
                            {site && /^https?:\/\//i.test(site) && <a href={site} target="_blank" rel="noopener noreferrer" className="btn btn-secondary btn-lg hover:no-underline max-md:h-[50px] max-md:w-[50px] max-md:rounded-[14px] max-md:px-0" aria-label={t("Ouvrir le site")}><IconExternal size={15} /> <span className="max-md:hidden">{t("Ouvrir le site")}</span></a>}
                          </div>
                        );
                      })()}
                      {/* Large : la colonne « Sécurité » à droite ; sinon sous la fiche. */}
                      <div className="grid items-start gap-6 min-[1500px]:grid-cols-[minmax(0,1fr)_300px]">
                        <div className="flex min-w-0 flex-col gap-6">
                          <ItemView payload={used(current.payload)} index={index} withoutOrganisation />
                          {isSecret(current.payload) && (
                            <AttachmentsPanel key={current.id} vault={vault} item={current} writable={itemWritable} offline={!!ctx.session.offline} session={ctx.session} onChanged={() => void load()} notify={ctx.notify} error={ctx.error} />
                          )}
                        </div>
                        <ItemAside vault={vault} item={current} index={index} all={everything} onHistory={emergency ? undefined : () => guard(() => setHistory(true))} />
                      </div>
                      </>)}
                    </>
                  ) : (
                    current.restricted
                      ? <p className="callout">{emergency
                          ? t("Élément à lecture restreinte : sa clé ne vous a pas encore été confiée. Elle le sera à la prochaine connexion de {0}.", emergency.grantor)
                          : t("Élément à lecture restreinte : réservé à certains membres de ce vault. Un admin peut vous l'ouvrir (Droits…).")}</p>
                      : <p className="callout callout-danger">{t("Impossible de déchiffrer cet élément :")} {current.error}{t(". Il a peut-être été chiffré avec une clé de vault antérieure, ou altéré.")}</p>
                  )}
                </div>
              </div>
            </>
          )}
        </section>
      </div>

      {folderMenu && (
        <>
          <div className="fixed inset-0 z-30" onClick={() => setFolderMenu(null)} />
          <div className="popover fixed z-40 w-44 py-1" role="menu" style={{ left: Math.max(8, Math.min(folderMenu.x - 176, window.innerWidth - 184)), top: Math.min(folderMenu.y + 4, window.innerHeight - 320) }}>
            {NEW_KINDS.filter((k) => k === "sep" || k === "group" || FOLDER_KINDS.has(k)).map((k, i) => {
              if (k === "sep") return <div key={i} className="menu-sep" />;
              const Icon = KIND_ICONS[k];
              return (
                <button key={k} role="menuitem" onClick={() => {
                  const folderId = folderMenu.folderId;
                  setFolderMenu(null);
                  if (k === "group") setNaming({ mode: "create", parentId: folderId });
                  else { setSelected(null); setMode({ kind: "new", itemKind: k, groupId: folderId }); }
                }} className="menu-item">
                  <Icon size={13} /> {capitalize(KIND_LABELS[k])}
                </button>
              );
            })}
          </div>
        </>
      )}
      {confirmDelete && current && (
        <ConfirmDialog
          title={t("Supprimer « {0} » ?", current.ok ? payloadName(current.payload) : current.id.slice(0, 8))}
          message={(current.ok && current.payload.kind === "group" ? t("Le dossier est supprimé ; ce qu'il contient remonte à la racine lors de la prochaine synchronisation de chaque appareil.") : t("Chaque appareil synchronisé le retire à son tour.")) + t(" Il reste dans la corbeille du vault, d'où il peut être restauré.") + (current.ok && current.payload.kind === "account" && items ? linkedNote(linkedItems(items, current.id).length) : "")}
          confirmLabel={t("Supprimer")}
          danger
          onConfirm={remove}
          onCancel={() => setConfirmDelete(false)}
        />
      )}
      {help && <ShortcutsHelp onClose={closeHelp} />}
      {rightsOpen && current?.ok && (
        <RightsDialog
          session={ctx.session}
          vault={vault}
          item={current}
          itemName={payloadName(current.payload)}
          rights={rights}
          onClose={closeRights}
          onSaved={(msg) => { setRightsOpen(false); ctx.notify(msg); void load(); }}
          onError={ctx.error}
        />
      )}
      {merging.dialog}
      {/* Le lien emporte les valeurs, pas les références : sans le vault,
          elles ne se résoudraient pas. */}
      {sharing && current?.ok && (() => {
        const p = used(current.payload);
        return isSecret(p) && <ShareLinkDialog session={ctx.session} item={p} onClose={closeSharing} />;
      })()}
      {history && current && (
        <ItemHistory
          vault={vault}
          item={current}
          index={index}
          writable={!!current && canEdit(current.id)}
          onClose={closeHistory}
          onRestored={() => { setHistory(false); ctx.notify(t("Version restaurée.")); void load(); }}
        />
      )}
      {moveTo && current?.ok && (
        <ConfirmDialog
          title={t("Déplacer vers « {0} » ?", moveTo.name)}
          message={t("« {0} » est re-chiffré sous la clé de {1} et retiré d'ici. {2} Ce qu'il référence (dossier, clé du trousseau, relais) ne suit pas : déplacez-les aussi si besoin.", payloadName(current.payload), moveTo.name, moveTo.kind === "shared" ? t("Tous les membres de ce vault pourront le lire, secrets compris.") : "")}
          confirmLabel={t("Déplacer")}
          onConfirm={doMove}
          onCancel={() => setMoveTo(null)}
        >
          {current.payload.kind === "group" && <p className="callout callout-warn">{t("Seul le dossier lui-même est déplacé, pas son contenu.")}</p>}
          {current.payload.kind === "account" && items && linkedItems(items, current.id).length > 0 && (
            <p className="callout callout-warn">{plural(linkedItems(items, current.id).length, "{0} élément de ce vault le reprend : il garde sa dernière copie, le lien ne suit pas. Déplacez-les ensemble (multisélection) pour le garder.", "{0} éléments de ce vault le reprennent : ils gardent leur dernière copie, le lien ne suit pas. Déplacez-les ensemble (multisélection) pour le garder.")}</p>
          )}
        </ConfirmDialog>
      )}
      {copyTo && current?.ok && (
        <ConfirmDialog
          title={t("Copier vers « {0} » ?", copyTo.name)}
          message={t("Une copie de « {0} » est créée dans {1}, re-chiffrée sous sa clé, sans pièces jointes ; l'original reste ici. {2}", payloadName(current.payload), copyTo.name, copyTo.kind === "shared" ? t("Tous les membres de ce vault pourront le lire, secrets compris.") : "")}
          confirmLabel={t("Copier")}
          onConfirm={doCopy}
          onCancel={() => setCopyTo(null)}
        />
      )}
    </div>
  );
}

/** Ce qui peut naître dans un dossier. */
const FOLDER_KINDS = new Set<ItemKind>(["login", "account", "note", "card", "identity", "api-key", "aws", "host", "sql-connection"]);

function payloadIdOf(p: Payload): string {
  return payloadEntity(p).id;
}

function capitalize(s: string): string {
  return s.charAt(0).toUpperCase() + s.slice(1);
}

/** Supprimer un compte enregistré : ce qui le reprend garde sa copie. */
function linkedNote(n: number): string {
  return n ? " " + plural(n, "{0} élément le reprend et garde sa dernière copie.", "{0} éléments le reprennent et gardent leur dernière copie.") : "";
}
