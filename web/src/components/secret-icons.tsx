/** Icônes des secrets et des outils, dans le trait de `ui-icons.tsx`
 * (boîte 16, trait 1.25) — à part pour garder ce fichier-là identique à
 * celui de Guiterm. */
type P = { size?: number; className?: string };

export function IconLogin({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <rect x="1.5" y="4" width="13" height="8" rx="1.5" stroke="currentColor" strokeWidth="1.25" />
      <circle cx="4.75" cy="8" r="0.9" fill="currentColor" />
      <circle cx="8" cy="8" r="0.9" fill="currentColor" />
      <circle cx="11.25" cy="8" r="0.9" fill="currentColor" />
    </svg>
  );
}

export function IconNote({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M3.5 1.5h6l3 3v10h-9z" stroke="currentColor" strokeWidth="1.25" strokeLinejoin="round" />
      <path d="M9.5 1.5v3h3M5.5 8h5M5.5 10.5h5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
    </svg>
  );
}

export function IconCard({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <rect x="1.5" y="3" width="13" height="10" rx="1.5" stroke="currentColor" strokeWidth="1.25" />
      <path d="M1.5 6.5h13" stroke="currentColor" strokeWidth="1.25" />
      <path d="M4 10h3" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
    </svg>
  );
}

export function IconIdentity({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <circle cx="8" cy="5.5" r="2.75" stroke="currentColor" strokeWidth="1.25" />
      <path d="M2.5 14c.6-3 2.7-4.5 5.5-4.5s4.9 1.5 5.5 4.5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
    </svg>
  );
}

/** Une clé d'API : des chevrons de code et une clé. */
export function IconApiKey({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <circle cx="5" cy="8" r="2.75" stroke="currentColor" strokeWidth="1.25" />
      <path d="M7.75 8h6.5M12 8v2.25M14.25 8v1.5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** Un compte enregistré : une personne et sa clé. */
export function IconAccount({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <circle cx="6" cy="5" r="2.5" stroke="currentColor" strokeWidth="1.25" />
      <path d="M1.75 13.5c.5-2.5 2.1-4 4.25-4 .9 0 1.7.25 2.35.7" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
      <circle cx="11.5" cy="9.75" r="1.75" stroke="currentColor" strokeWidth="1.25" />
      <path d="M11.5 11.5v3M11.5 13.25h1.5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
    </svg>
  );
}

export function IconStar({ size = 16, className, filled }: P & { filled?: boolean }) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill={filled ? "currentColor" : "none"} className={className}>
      <path d="M8 1.8l1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z" stroke="currentColor" strokeWidth="1.25" strokeLinejoin="round" />
    </svg>
  );
}

export function IconDice({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <rect x="2" y="2" width="12" height="12" rx="2" stroke="currentColor" strokeWidth="1.25" />
      <circle cx="5.5" cy="5.5" r="1" fill="currentColor" />
      <circle cx="10.5" cy="5.5" r="1" fill="currentColor" />
      <circle cx="8" cy="8" r="1" fill="currentColor" />
      <circle cx="5.5" cy="10.5" r="1" fill="currentColor" />
      <circle cx="10.5" cy="10.5" r="1" fill="currentColor" />
    </svg>
  );
}

export function IconGlobe({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <circle cx="8" cy="8" r="6.25" stroke="currentColor" strokeWidth="1.25" />
      <path d="M1.75 8h12.5M8 1.75c2 2 2 10.5 0 12.5M8 1.75c-2 2-2 10.5 0 12.5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
    </svg>
  );
}

export function IconPasskey({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <circle cx="6" cy="5" r="2.5" stroke="currentColor" strokeWidth="1.25" />
      <path d="M1.5 13.5c.5-2.6 2.2-4 4.5-4 1 0 1.9.3 2.6.8" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
      <circle cx="11.5" cy="9.5" r="2" stroke="currentColor" strokeWidth="1.25" />
      <path d="M11.5 11.5v3l1.2-1" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function IconTools({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M8 2v7M5.5 6.5L8 9l2.5-2.5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M2.5 10.5v2a1.5 1.5 0 001.5 1.5h8a1.5 1.5 0 001.5-1.5v-2" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
    </svg>
  );
}

export function IconShieldClock({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M8 1.5l5 2v4c0 3.2-2.1 5.6-5 7-2.9-1.4-5-3.8-5-7v-4z" stroke="currentColor" strokeWidth="1.25" strokeLinejoin="round" />
      <path d="M8 5.5v3l1.8 1.2" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** L'historique d'un élément : une horloge qui revient en arrière. */
export function IconHistory({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M2.5 8a5.5 5.5 0 1 0 1.6-3.9" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
      <path d="M2.2 2.2v2.6h2.6" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M8 5v3.2l2 1.3" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** Un lien de partage : deux maillons. */
export function IconLink({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M6.75 9.25a2.75 2.75 0 0 0 3.9 0l2.1-2.1a2.75 2.75 0 0 0-3.9-3.9l-.95.95" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
      <path d="M9.25 6.75a2.75 2.75 0 0 0-3.9 0l-2.1 2.1a2.75 2.75 0 0 0 3.9 3.9l.95-.95" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** L'accès d'urgence : une bouée. */
export function IconLifebuoy({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <circle cx="8" cy="8" r="6.25" stroke="currentColor" strokeWidth="1.25" />
      <circle cx="8" cy="8" r="2.75" stroke="currentColor" strokeWidth="1.25" />
      <path d="M3.6 3.6l2.45 2.45M12.4 3.6L9.95 6.05M3.6 12.4l2.45-2.45M12.4 12.4L9.95 9.95" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
    </svg>
  );
}

/** Le rapport de santé : un pouls. */
export function IconPulse({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M1.5 8.5h3l1.5-4 3 8 1.75-5.5 1.25 1.5h2.5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** Une pièce jointe : un trombone. */
export function IconPaperclip({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M10.5 5.5l-4.6 4.6a1.3 1.3 0 0 0 1.85 1.85l5-5a2.6 2.6 0 0 0-3.7-3.7l-5.1 5.1a3.9 3.9 0 0 0 5.5 5.5l4.3-4.3" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** L'accueil : une maison. */
export function IconHome({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M2.25 7 8 2.25 13.75 7v6.25a.75.75 0 0 1-.75.75H10V9.75H6V14H3a.75.75 0 0 1-.75-.75z" stroke="currentColor" strokeWidth="1.25" strokeLinejoin="round" />
    </svg>
  );
}

/** Réduire en bulle (Android) : une bulle détachée d'un cadre. */
export function IconBubble({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M9 2.75H3.5a.75.75 0 0 0-.75.75v9a.75.75 0 0 0 .75.75h9a.75.75 0 0 0 .75-.75V8" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
      <circle cx="12" cy="4" r="2.25" stroke="currentColor" strokeWidth="1.25" />
    </svg>
  );
}

/** Un vault partagé : deux personnes. */
export function IconUsers({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <circle cx="6" cy="5.25" r="2.25" stroke="currentColor" strokeWidth="1.25" />
      <path d="M1.75 13.5a4.25 4.25 0 0 1 8.5 0" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
      <path d="M10.5 3.1a2.25 2.25 0 0 1 0 4.3M12 9.6a4.25 4.25 0 0 1 2.25 3.9" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
    </svg>
  );
}

/** Une info au clic : un « i » cerclé. */
export function IconInfo({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <circle cx="8" cy="8" r="6.25" stroke="currentColor" strokeWidth="1.25" />
      <path d="M8 7.25v3.75M8 5.1v.05" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
    </svg>
  );
}

/** Se déconnecter : une porte et une flèche qui sort. */
export function IconLogout({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M6.5 2.25H3.75a1 1 0 0 0-1 1v9.5a1 1 0 0 0 1 1H6.5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
      <path d="M10.5 5 13.5 8l-3 3M13.25 8H6.5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** Plus d'actions : trois points. */
export function IconDots({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="currentColor" className={className}>
      <circle cx="3.5" cy="8" r="1.25" />
      <circle cx="8" cy="8" r="1.25" />
      <circle cx="12.5" cy="8" r="1.25" />
    </svg>
  );
}

/** Trier : deux flèches opposées. */
export function IconSort({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M5 2.5v11M2.75 11.25 5 13.5l2.25-2.25M11 13.5v-11M8.75 4.75 11 2.5l2.25 2.25" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

/** Nouveau dossier : un dossier et un plus. */
export function IconFolderPlus({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M1.75 4.5a1 1 0 0 1 1-1h3l1.5 1.5h5.5a1 1 0 0 1 1 1v6.5a1 1 0 0 1-1 1h-10a1 1 0 0 1-1-1z" stroke="currentColor" strokeWidth="1.25" strokeLinejoin="round" />
      <path d="M8 7.5v3.5M6.25 9.25h3.5" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" />
    </svg>
  );
}

/** Le déverrouillage biométrique (Android) : une empreinte. */
export function IconFingerprint({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M3.4 5.2A5.25 5.25 0 0 1 13.2 6.5" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
      <path d="M2.75 8.6c.2-.7.35-1.3.6-1.9M13.3 8.4c0 1.3-.2 2.5-.6 3.6" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
      <path d="M5.1 12.9c.6-1.3 1-2.8 1-4.4a1.9 1.9 0 0 1 3.8 0c0 2-.4 3.8-1.1 5.3" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
      <path d="M4.1 10.9c.3-.8.5-1.6.5-2.4a3.4 3.4 0 0 1 6.8 0c0 .8-.1 1.6-.2 2.3" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
      <path d="M8 8.5c0 2.2-.5 4.2-1.4 5.8" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
    </svg>
  );
}

export function IconCamera({ size = 16, className }: P) {
  return (
    <svg width={size} height={size} viewBox="0 0 16 16" fill="none" className={className}>
      <path d="M2.75 4.5h2.1l1.2-1.75h3.9l1.2 1.75h2.1c.7 0 1.25.55 1.25 1.25v6.5c0 .7-.55 1.25-1.25 1.25H2.75c-.7 0-1.25-.55-1.25-1.25v-6.5c0-.7.55-1.25 1.25-1.25Z" stroke="currentColor" strokeWidth="1.25" strokeLinejoin="round" />
      <circle cx="8" cy="8.75" r="2.4" stroke="currentColor" strokeWidth="1.25" />
    </svg>
  );
}
