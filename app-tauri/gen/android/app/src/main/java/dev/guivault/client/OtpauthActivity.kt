package dev.guivault.client

import android.app.Activity
import android.content.Intent
import android.os.Bundle

/**
 * « Ouvrir avec GuiVault » un lien `otpauth://` : celui d'un lecteur de QR
 * code, d'une page, d'une autre application (`docs/ANDROID.md`). Le lien
 * attend en mémoire ([PendingOtp]) que l'interface le prenne
 * (`web/app/src/android.ts`), puis GuiVault s'ouvre — rien n'est
 * enregistré sans que l'utilisateur le confirme.
 *
 * Une activité à part, sans écran, hors des récentes : le secret que porte
 * le lien ne reste pas dans l'intent de [MainActivity], qu'Android garde
 * avec sa tâche.
 */
class OtpauthActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val uri = intent?.takeIf { it.action == Intent.ACTION_VIEW }?.dataString
        if (uri != null && uri.startsWith("otpauth://", ignoreCase = true)) PendingOtp.put(uri)
        startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_REORDER_TO_FRONT))
        finish()
    }
}

/** Le dernier lien `otpauth://` reçu, en mémoire seulement, dix minutes au
 * plus — le temps d'ouvrir le coffre. */
object PendingOtp {
    private const val TTL_MS = 10 * 60 * 1000L

    @Volatile private var pending: Pair<String, Long>? = null

    @Synchronized
    fun put(uri: String) {
        pending = uri to System.currentTimeMillis()
    }

    /** Le lien en attente, retiré ; `null` s'il n'y en a pas ou qu'il a
     * trop attendu. */
    @Synchronized
    fun take(): String? {
        val p = pending ?: return null
        pending = null
        return p.first.takeIf { System.currentTimeMillis() - p.second < TTL_MS }
    }
}
