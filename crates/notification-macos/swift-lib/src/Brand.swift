import Cocoa

/// Takeaway's brand kit for the meeting reminder: Paper in light mode, Night in dark.
/// A copy of packages/design-system/src/tokens.css (card, border, primary); keep them in step.
struct Brand: Equatable {
  let surface: NSColor
  let line: NSColor
  let ink: NSColor
  let muted: NSColor
  let accent: NSColor
  let accentHover: NSColor
  let onAccent: NSColor
  let hover: NSColor

  static let controlRadius: CGFloat = 6

  static let paper = Brand(
    surface: rgb(0xfbf8f2), line: rgb(0xe3d9c8), ink: rgb(0x17130f), muted: rgb(0x6b6259),
    accent: rgb(0x4a5a9a), accentHover: rgb(0x3d4b82), onAccent: rgb(0xffffff),
    hover: rgb(0xf6f1e8))

  static let night = Brand(
    surface: rgb(0x1c1c1e), line: rgb(0x3a3a3f), ink: rgb(0xededed), muted: rgb(0xa1a1a1),
    accent: rgb(0x9aa8dc), accentHover: rgb(0xb3bee6), onAccent: rgb(0x1c1c1e),
    hover: rgb(0x2a2a2e))

  /// Follows the system appearance, or the app's own when it sets one.
  static func current(_ appearance: NSAppearance = NSApp.effectiveAppearance) -> Brand {
    appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? .night : .paper
  }

  /// The Ring and dot mark on its 48-point grid, filled even-odd.
  static func mark(color: NSColor, size: CGFloat) -> NSImage {
    let image = NSImage(size: NSSize(width: size, height: size), flipped: false) { rect in
      let path = NSBezierPath()
      for radius: CGFloat in [20, 13, 6] {
        path.appendOval(
          in: NSRect(x: 24 - radius, y: 24 - radius, width: radius * 2, height: radius * 2))
      }
      path.windingRule = .evenOdd
      var scale = AffineTransform(scale: rect.width / 48)
      scale.append(AffineTransform(translationByX: rect.minX, byY: rect.minY))
      path.transform(using: scale)
      color.setFill()
      path.fill()
      return true
    }
    image.accessibilityDescription = "Takeaway"
    return image
  }

  private static func rgb(_ value: UInt32) -> NSColor {
    NSColor(
      srgbRed: CGFloat((value >> 16) & 0xFF) / 255, green: CGFloat((value >> 8) & 0xFF) / 255,
      blue: CGFloat(value & 0xFF) / 255, alpha: 1)
  }
}
