/** Un routeur minuscule sur le fragment : `#/vault/<id>`,
 * `#/vault/<id>/item/<id>`, `#/vault/<id>/new/<genre>` (créer, depuis l'accueil), `#/vault/<id>/settings`, `#/vault/<id>/tools`, `#/vault/<id>/trash`, `#/settings/<section>`, `#/more`,
 * `#/invitations`, `#/generator`, `#/totp`, `#/sends`, `#/health`, `#/admin`, `#/send/<id>/<secret>` et `#/relay/<demande>`
 * — un lien de partage, ouvert sans compte (le secret reste dans le
 * fragment, le serveur ne le voit jamais). `#/account` d'avant mène au
 * compte dans les paramètres. */
import { useEffect, useState } from "react";

export type Route =
  | { page: "home" }
  /** `item` : l'élément à ouvrir (recherche globale). */
  | { page: "vault"; id: string; item?: string; create?: string }
  | { page: "vault-settings"; id: string }
  | { page: "vault-tools"; id: string }
  | { page: "vault-trash"; id: string }
  | { page: "settings"; section: SettingsSection }
  /** Mobile : l'onglet « Réglages » (compte, sécurité, outils) ; au bureau,
   * les paramètres. */
  | { page: "more" }
  | { page: "invitations" }
  | { page: "generator" }
  | { page: "totp" }
  | { page: "sends" }
  | { page: "health" }
  | { page: "tag"; tag: string }
  /** Administration du serveur (comptes, inscriptions) : administrateurs. */
  | { page: "admin" }
  /** Un lien de partage reçu : public, hors session. */
  | { page: "send"; id: string; secret: string }
  /** Le relais WebAuthn de l'extension (`lib/relay.ts`). */
  | { page: "relay"; request: string };

export type SettingsSection = "apparence" | "compte" | "securite" | "saisie" | "agent-ssh" | "application" | "urgence" | "sessions";
const SECTIONS: SettingsSection[] = ["apparence", "compte", "securite", "saisie", "agent-ssh", "application", "urgence", "sessions"];

export function parseRoute(hash: string): Route {
  const parts = hash.replace(/^#\/?/, "").split("/").filter(Boolean);
  if (parts[0] === "vault" && parts[1]) {
    if (parts[2] === "settings") return { page: "vault-settings", id: parts[1] };
    if (parts[2] === "tools") return { page: "vault-tools", id: parts[1] };
    if (parts[2] === "trash") return { page: "vault-trash", id: parts[1] };
    if (parts[2] === "item" && parts[3]) return { page: "vault", id: parts[1], item: parts[3] };
    if (parts[2] === "new" && parts[3]) return { page: "vault", id: parts[1], create: parts[3] };
    return { page: "vault", id: parts[1] };
  }
  if (parts[0] === "account") return { page: "settings", section: "compte" };
  if (parts[0] === "settings") return { page: "settings", section: SECTIONS.find((s) => s === parts[1]) ?? "apparence" };
  if (parts[0] === "more") return { page: "more" };
  if (parts[0] === "invitations") return { page: "invitations" };
  if (parts[0] === "generator") return { page: "generator" };
  if (parts[0] === "totp") return { page: "totp" };
  if (parts[0] === "sends") return { page: "sends" };
  if (parts[0] === "health") return { page: "health" };
  if (parts[0] === "tag" && parts[1]) {
    try {
      return { page: "tag", tag: decodeURIComponent(parts.slice(1).join("/")) };
    } catch {
      return { page: "home" };
    }
  }
  if (parts[0] === "admin") return { page: "admin" };
  if (parts[0] === "send" && parts[1]) return { page: "send", id: parts[1], secret: parts[2] ?? "" };
  if (parts[0] === "relay" && parts[1]) return { page: "relay", request: parts[1] };
  return { page: "home" };
}

export function routeHash(r: Route): string {
  switch (r.page) {
    case "home": return "#/";
    case "vault": return r.item ? `#/vault/${r.id}/item/${r.item}` : r.create ? `#/vault/${r.id}/new/${r.create}` : `#/vault/${r.id}`;
    case "vault-settings": return `#/vault/${r.id}/settings`;
    case "vault-tools": return `#/vault/${r.id}/tools`;
    case "vault-trash": return `#/vault/${r.id}/trash`;
    case "settings": return `#/settings/${r.section}`;
    case "more": return "#/more";
    case "invitations": return "#/invitations";
    case "generator": return "#/generator";
    case "totp": return "#/totp";
    case "sends": return "#/sends";
    case "health": return "#/health";
    case "tag": return `#/tag/${encodeURIComponent(r.tag)}`;
    case "admin": return "#/admin";
    case "send": return `#/send/${r.id}/${r.secret}`;
    case "relay": return `#/relay/${r.request}`;
  }
}

export function navigate(r: Route) {
  window.location.hash = routeHash(r);
}

export function useRoute(): Route {
  const [route, setRoute] = useState<Route>(() => parseRoute(window.location.hash));
  useEffect(() => {
    const on = () => setRoute(parseRoute(window.location.hash));
    window.addEventListener("hashchange", on);
    return () => window.removeEventListener("hashchange", on);
  }, []);
  return route;
}
