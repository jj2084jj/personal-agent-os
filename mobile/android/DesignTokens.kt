// Semantic DesignTokens mapped 1:1 from root DESIGN.md (Coinbase-design-analysis, POL-UI-01).
//
// Invariants:
// - Primary CTAs use accentPrimary (0xFF0052FF) with RADIUS_PILL (100).
// - Semantic status colors (statusOk, statusWarn, statusDanger) are strictly for text,
//   indicator dots, and subtle borders — never filled button backgrounds.
// - Pairing QR codes always render on static white (0xFFFFFFFF) with dark ink (0xFF0A0B0D).
// - Zero UI emojis: use Material Symbols and explicit text labels only.

package dev.pao.mobile.design

data class DesignTokenPalette(
    val surfaceCanvas: Long,
    val surfacePanel: Long,
    val surfaceElevated: Long,
    val surfaceStrong: Long,
    val surfaceUserBubble: Long,
    val surfaceCode: Long,
    val surfaceSensitive: Long,
    val textPrimary: Long,
    val textSecondary: Long,
    val textMuted: Long,
    val textDisabled: Long,
    val textInverse: Long,
    val accentPrimary: Long,
    val accentActive: Long,
    val accentDisabled: Long,
    val statusInfo: Long,
    val statusOk: Long,
    val statusWarn: Long,
    val statusDanger: Long,
    val statusUncertain: Long,
    val borderSubtle: Long,
    val borderStrong: Long,
    val borderFocus: Long,
)

object DesignTokens {
    /** Pill radius (dp) for all CTA buttons, chips, search pills, and badges. */
    const val RADIUS_PILL: Int = 100
    const val RADIUS_CARD_XL: Int = 24
    const val RADIUS_CARD_LG: Int = 16
    const val RADIUS_INPUT_MD: Int = 12

    /** Static high-contrast QR surface and ink preserved across Light and Dark modes (ADR-023). */
    const val QR_SURFACE_LIGHT_HEX: Long = 0xFFFFFFFFL
    const val QR_MODULE_DARK_HEX: Long = 0xFF0A0B0DL

    /** Policy guard: semantic status colors must never be used as filled button backgrounds. */
    const val STATUS_COLOR_FORBIDS_BUTTON_FILL: Boolean = true

    val coinbaseLight = DesignTokenPalette(
        surfaceCanvas = 0xFFFFFFFFL,
        surfacePanel = 0xFFF7F7F7L,
        surfaceElevated = 0xFFFFFFFFL,
        surfaceStrong = 0xFFEEF0F3L,
        surfaceUserBubble = 0xFFEEF0F3L,
        surfaceCode = 0xFFEEF0F3L,
        surfaceSensitive = 0xFF0A0B0DL,
        textPrimary = 0xFF0A0B0DL,
        textSecondary = 0xFF5B616EL,
        textMuted = 0xFF7C828AL,
        textDisabled = 0xFFA8ACB3L,
        textInverse = 0xFFFFFFFFL,
        accentPrimary = 0xFF0052FFL,
        accentActive = 0xFF003ECCL,
        accentDisabled = 0xFFA8B8CCL,
        statusInfo = 0xFF0052FFL,
        statusOk = 0xFF05B169L,
        statusWarn = 0xFFF4B000L,
        statusDanger = 0xFFCF202FL,
        statusUncertain = 0xFF0A0B0DL,
        borderSubtle = 0xFFEEF0F3L,
        borderStrong = 0xFFDEE1E6L,
        borderFocus = 0xFF0052FFL,
    )

    val coinbaseDark = DesignTokenPalette(
        surfaceCanvas = 0xFF0A0B0DL,
        surfacePanel = 0xFF16181CL,
        surfaceElevated = 0xFF16181CL,
        surfaceStrong = 0xFF22252BL,
        surfaceUserBubble = 0xFF22252BL,
        surfaceCode = 0xFF22252BL,
        surfaceSensitive = 0xFF0A0B0DL,
        textPrimary = 0xFFFFFFFFL,
        textSecondary = 0xFFA8ACB3L,
        textMuted = 0xFF7C828AL,
        textDisabled = 0xFFA8ACB3L,
        textInverse = 0xFFFFFFFFL,
        accentPrimary = 0xFF0052FFL,
        accentActive = 0xFF003ECCL,
        accentDisabled = 0xFFA8B8CCL,
        statusInfo = 0xFF0052FFL,
        statusOk = 0xFF05B169L,
        statusWarn = 0xFFF4B000L,
        statusDanger = 0xFFCF202FL,
        statusUncertain = 0xFF0A0B0DL,
        borderSubtle = 0xFF22252BL,
        borderStrong = 0xFF32363FL,
        borderFocus = 0xFF0052FFL,
    )

    fun palette(isDark: Boolean): DesignTokenPalette =
        if (isDark) coinbaseDark else coinbaseLight
}
