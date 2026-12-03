// Semantic DesignTokens mapped 1:1 from root DESIGN.md (Coinbase-design-analysis, POL-UI-01).
//
// Invariants:
// - Primary CTAs use accentPrimary (0x0052FF) with radiusPill (100).
// - Semantic status colors (statusOk, statusWarn, statusDanger) are strictly for text,
//   indicator dots, and subtle borders — never filled button backgrounds.
// - Pairing QR codes always render on static white (0xFFFFFF) with dark ink (0x0A0B0D).
// - Zero UI emojis: use SF Symbols and explicit text labels only.

import Foundation

public struct DesignTokenPalette: Equatable, Sendable {
    public let surfaceCanvas: UInt32
    public let surfacePanel: UInt32
    public let surfaceElevated: UInt32
    public let surfaceStrong: UInt32
    public let surfaceUserBubble: UInt32
    public let surfaceCode: UInt32
    public let surfaceSensitive: UInt32
    public let textPrimary: UInt32
    public let textSecondary: UInt32
    public let textMuted: UInt32
    public let textDisabled: UInt32
    public let textInverse: UInt32
    public let accentPrimary: UInt32
    public let accentActive: UInt32
    public let accentDisabled: UInt32
    public let statusInfo: UInt32
    public let statusOk: UInt32
    public let statusWarn: UInt32
    public let statusDanger: UInt32
    public let statusUncertain: UInt32
    public let borderSubtle: UInt32
    public let borderStrong: UInt32
    public let borderFocus: UInt32

    public static let coinbaseLight = DesignTokenPalette(
        surfaceCanvas: 0xFFFFFF,
        surfacePanel: 0xF7F7F7,
        surfaceElevated: 0xFFFFFF,
        surfaceStrong: 0xEEF0F3,
        surfaceUserBubble: 0xEEF0F3,
        surfaceCode: 0xEEF0F3,
        surfaceSensitive: 0x0A0B0D,
        textPrimary: 0x0A0B0D,
        textSecondary: 0x5B616E,
        textMuted: 0x7C828A,
        textDisabled: 0xA8ACB3,
        textInverse: 0xFFFFFF,
        accentPrimary: 0x0052FF,
        accentActive: 0x003ECC,
        accentDisabled: 0xA8B8CC,
        statusInfo: 0x0052FF,
        statusOk: 0x05B169,
        statusWarn: 0xF4B000,
        statusDanger: 0xCF202F,
        statusUncertain: 0x0A0B0D,
        borderSubtle: 0xEEF0F3,
        borderStrong: 0xDEE1E6,
        borderFocus: 0x0052FF
    )

    public static let coinbaseDark = DesignTokenPalette(
        surfaceCanvas: 0x0A0B0D,
        surfacePanel: 0x16181C,
        surfaceElevated: 0x16181C,
        surfaceStrong: 0x22252B,
        surfaceUserBubble: 0x22252B,
        surfaceCode: 0x22252B,
        surfaceSensitive: 0x0A0B0D,
        textPrimary: 0xFFFFFF,
        textSecondary: 0xA8ACB3,
        textMuted: 0x7C828A,
        textDisabled: 0xA8ACB3,
        textInverse: 0xFFFFFF,
        accentPrimary: 0x0052FF,
        accentActive: 0x003ECC,
        accentDisabled: 0xA8B8CC,
        statusInfo: 0x0052FF,
        statusOk: 0x05B169,
        statusWarn: 0xF4B000,
        statusDanger: 0xCF202F,
        statusUncertain: 0x0A0B0D,
        borderSubtle: 0x22252B,
        borderStrong: 0x32363F,
        borderFocus: 0x0052FF
    )
}

public enum DesignTokens {
    /// Pill radius for all CTA buttons, chips, search pills, and badges.
    public static let radiusPill: CGFloat = 100
    public static let radiusCardXL: CGFloat = 24
    public static let radiusCardLG: CGFloat = 16
    public static let radiusInputMD: CGFloat = 12

    /// Static high-contrast QR surface and ink preserved across Light and Dark modes (ADR-023).
    public static let qrSurfaceLightHex: UInt32 = 0xFFFFFF
    public static let qrModuleDarkHex: UInt32 = 0x0A0B0D

    /// Policy guard: semantic status colors must never be used as filled button backgrounds.
    public static let statusColorForbidsButtonFill: Bool = true

    public static func palette(isDark: Bool) -> DesignTokenPalette {
        isDark ? .coinbaseDark : .coinbaseLight
    }
}
