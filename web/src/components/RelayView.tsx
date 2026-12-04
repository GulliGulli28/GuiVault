import { useEffect, useMemo, useRef, useState } from "react";
import { deliverRelayResult, parseRelayRequest, relayAssert, relayErrorText, type RelayPurpose, type RelayResult } from "../lib/relay";
import { Logo } from "./Logo";
import { t } from "../lib/i18n";

const TITLES: Record<RelayPurpose, () => string> = {
  "second-factor": () => t("Connexion de l'extension"),
  unlock: () => t("Déverrouiller l'extension"),
  enroll: () => t("Passkey pour l'extension"),
};

const LINES: Record<RelayPurpose, () => string> = {
  "second-factor": () => t("Signez avec votre clé de sécurité pour terminer la connexion."),
  unlock: () => t("Utilisez la passkey choisie pour l'extension."),
  enroll: () => t("Choisissez une passkey de ce compte."),
};

/** Le relais WebAuthn de l'extension (`#/relay/<demande>`, `lib/relay.ts`),
 * hors session : rien ne part avant « Continuer », la réponse ne va qu'à
 * l'extension qui a ouvert la fenêtre. */
export function RelayView({ request }: { request: string }) {
  const req = useMemo(() => parseRelayRequest(request), [request]);
  const [state, setState] = useState<"idle" | "busy" | "done" | "cancelled">("idle");
  const [error, setError] = useState<string | null>(null);
  const stop = useRef<(() => void) | null>(null);
  useEffect(() => () => stop.current?.(), []);

  const deliver = (result: RelayResult) => {
    if (!req) return;
    stop.current?.();
    stop.current = deliverRelayResult(req.nonce, result);
  };

  const go = async () => {
    if (!req) return;
    setState("busy");
    setError(null);
    const result = await relayAssert(req);
    if (result.ok) {
      deliver(result);
      setState("done");
    } else if (result.error === "cancelled") {
      setState("idle");
      setError(relayErrorText(result));
    } else {
      // L'extension le dit aussi, mais la fenêtre reste : on peut réessayer.
      setState("idle");
      setError(relayErrorText(result));
    }
  };

  const cancel = () => {
    deliver({ ok: false, error: "cancelled" });
    setState("cancelled");
  };

  let body;
  if (!req) {
    body = <p className="callout callout-danger">{t("Demande de l'extension illisible.")}</p>;
  } else if (state === "done") {
    body = <p className="callout">{t("C'est fait : retournez à l'extension.")}</p>;
  } else if (state === "cancelled") {
    body = <p className="callout">{t("Annulé : vous pouvez fermer cette fenêtre.")}</p>;
  } else {
    body = (
      <div className="card flex flex-col gap-3 p-4">
        <span className="text-[13px] text-[var(--c-text-muted)]">{LINES[req.purpose]()}</span>
        {error && <p className="callout callout-danger">{error}</p>}
        <button type="button" onClick={() => void go()} disabled={state === "busy"} autoFocus className="btn btn-primary btn-lg w-full">
          {state === "busy" ? t("En attente de la passkey…") : t("Continuer")}
        </button>
        <button type="button" onClick={cancel} disabled={state === "busy"} className="btn btn-ghost w-full">{t("Annuler")}</button>
      </div>
    );
  }

  return (
    <div className="flex min-h-full items-start justify-center p-4 pt-[8vh]">
      <div className="w-full max-w-md">
        <div className="mb-5 flex items-center gap-3 text-[var(--c-text)]">
          <Logo size={40} />
          <div className="min-w-0">
            <h1 className="truncate text-[15px] font-semibold leading-tight">{req ? TITLES[req.purpose]() : t("Extension GuiVault")}</h1>
            <p className="truncate text-[11.5px] text-[var(--c-text-muted)]">{t("GuiVault — {0}", location.host)}</p>
          </div>
        </div>
        {body}
      </div>
    </div>
  );
}
