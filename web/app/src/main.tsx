import React from "react";
import ReactDOM from "react-dom/client";
import App from "../../src/App";
import "../../src/index.css";
import "../../src/touch.css";
import "../../src/fonts";
import { installPreferences } from "../../src/lib/preferences";
import { setDeviceLabel } from "../../src/lib/session";
import { AppWelcome } from "./AppWelcome";
import { installAutoType } from "./autotypeBridge";
import { installClipboard } from "./clipboardBridge";
import { installSystem } from "./systemBridge";
import { installBackups } from "./backupBridge";
import { installUpdateNotice, installUpdater } from "./updaterBridge";
import { installCoffres } from "./coffreBridge";
import { installCoffreFiles } from "./coffreFileBridge";
import { installKeyFiles } from "./keyFileBridge";
import { installBubble } from "./bubbleBridge";
import { installBiometric } from "./biometricBridge";
import { installAutofill } from "./autofillBridge";
import { installSshAgent } from "./sshAgentBridge";
import { installSiteFetch } from "./siteFetchBridge";
import { installExternalLinks } from "./links";
import { detectMobile, installInsets, isMobile } from "./mobile";
import { installAndroid } from "./android";

// Comme l'interface web (`src/main.tsx`), sans le service worker : l'app
// embarque déjà son interface.
installPreferences();
setDeviceLabel("Application GuiVault");

// Ce que l'application ajoute (saisie automatique, presse-papiers natif)
// d'abord — quelques millisecondes : les composants regardent au rendu si
// c'est là.
// Sur mobile (Android), pas d'updater : les mises à jour passent par
// l'installation d'un APK.
installInsets();
installAndroid();
installExternalLinks();
void detectMobile().then(() => {
  installBackups();
  if (isMobile()) installUpdateNotice();
  else installUpdater();
  installCoffres();
  installCoffreFiles();
  installKeyFiles();
  installSiteFetch(isMobile());
  // Le pont système (verrou de session, zone de notification, démarrage,
  // extension) n'a pas de sens sur Android : pas de catégorie « Application ».
  return Promise.allSettled([installAutoType(), installClipboard(), isMobile() ? Promise.resolve() : installSystem(), installBubble(), installBiometric(), installAutofill(), isMobile() ? Promise.resolve() : installSshAgent()]);
}).finally(() => {
  ReactDOM.createRoot(document.getElementById("root")!).render(
    <React.StrictMode>
      <App Welcome={AppWelcome} />
    </React.StrictMode>,
  );
});
