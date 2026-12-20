import Cocoa
import XCTest

@testable import swift_lib

@_cdecl("rust_on_collapsed_confirm")
func rustOnCollapsedConfirm(_: UnsafePointer<CChar>, _: Int32) {}

var bridgeCalls: [String] = []

@_cdecl("rust_on_expanded_accept")
func rustOnExpandedAccept(_ key: UnsafePointer<CChar>, _: Int32) {
  bridgeCalls.append("accept:" + String(cString: key))
}

@_cdecl("rust_on_dismiss")
func rustOnDismiss(_ key: UnsafePointer<CChar>, _: Int32) {
  bridgeCalls.append("dismiss:" + String(cString: key))
}

@_cdecl("rust_on_collapsed_timeout")
func rustOnCollapsedTimeout(_: UnsafePointer<CChar>, _: Int32) {}

@_cdecl("rust_on_expanded_start_time_reached")
func rustOnExpandedStartTimeReached(_: UnsafePointer<CChar>, _: Int32) {}

@_cdecl("rust_on_option_selected")
func rustOnOptionSelected(_: UnsafePointer<CChar>, _: Int32) {}

@_cdecl("rust_on_footer_action")
func rustOnFooterAction(_: UnsafePointer<CChar>, _: Int32) {}

final class NotificationManagerTests: XCTestCase {
  private let manager = NotificationManager.shared

  override func setUp() {
    super.setUp()
    resetManager()
  }

  override func tearDown() {
    resetManager()
    super.tearDown()
  }

  func testCapacityEvictionShrinksBookkeepingSynchronously() {
    let notifications = (0..<manager.maxNotifications).map { makeNotification(index: $0) }
    for notification in notifications {
      manager.activeNotifications[notification.key] = notification
      manager.hoverStates[notification.key] = false
    }

    manager.manageNotificationLimit()

    XCTAssertEqual(manager.activeNotifications.count, manager.maxNotifications - 1)
    XCTAssertNil(manager.activeNotifications[notifications[0].key])
  }

  func testRemovalIsIdempotentAndDoesNotRemoveReplacementWithSameKey() {
    let original = makeNotification(index: 0, key: "meeting")
    let replacement = makeNotification(index: 1, key: "meeting")
    manager.activeNotifications[original.key] = replacement
    manager.hoverStates[original.key] = true

    XCTAssertFalse(manager.removeNotification(original))
    XCTAssertTrue(manager.activeNotifications[original.key] === replacement)
    XCTAssertTrue(manager.removeNotification(replacement))
    XCTAssertFalse(manager.removeNotification(replacement))
    XCTAssertNil(manager.activeNotifications[original.key])
    XCTAssertNil(manager.hoverStates[original.key])
  }

  func testReplacingAKeyDismissesTheExistingNotificationBeforeInsertion() {
    let original = makeNotification(index: 0, key: "meeting")
    manager.activeNotifications[original.key] = original
    manager.hoverStates[original.key] = true

    manager.dismissExistingNotification(forKey: original.key)

    XCTAssertNil(manager.activeNotifications[original.key])
    XCTAssertNil(manager.hoverStates[original.key])
  }

  func testActionButtonKeepsTitleWidth() {
    let button = CompactActionButton()
    button.title = "Open Takeaway"
    button.font = NSFont.systemFont(ofSize: Fonts.buttonSize, weight: Fonts.buttonWeight)

    let textWidth = ("Open Takeaway" as NSString).size(
      withAttributes: [.font: button.font!]
    ).width

    XCTAssertGreaterThanOrEqual(button.intrinsicContentSize.width, ceil(textWidth + 24))
    XCTAssertEqual(button.intrinsicContentSize.height, 28)
  }

  func testStartedNotificationsLingerFiveMinutesAfterStart() {
    let start = Date(timeIntervalSince1970: 1_700_000_000)

    XCTAssertEqual(
      NotificationSchedule.dismissDelay(
        afterStart: start, now: start.addingTimeInterval(2 * 60)),
      3 * 60,
      accuracy: 0.001)
    XCTAssertEqual(
      NotificationSchedule.dismissDelay(
        afterStart: start, now: start.addingTimeInterval(5 * 60)),
      0,
      accuracy: 0.001)
    XCTAssertLessThan(
      NotificationSchedule.dismissDelay(
        afterStart: start, now: start.addingTimeInterval(6 * 60)),
      0)
  }

  func testReminderCountsDownInWholeMinutes() {
    XCTAssertEqual(NotificationInstance.startsInText(118), "Starts in 2 minutes")
    XCTAssertEqual(NotificationInstance.startsInText(80), "Starts in 1 minute")
    XCTAssertEqual(NotificationInstance.startsInText(42), "Starts in under a minute")
  }

  func testReminderFollowsTheSystemAppearance() {
    XCTAssertEqual(Brand.current(NSAppearance(named: .aqua)!), .paper)
    XCTAssertEqual(Brand.current(NSAppearance(named: .darkAqua)!), .night)
    let mark = Brand.mark(color: Brand.paper.accent, size: 28)
    XCTAssertEqual(mark.size, NSSize(width: 28, height: 28))
  }

  /// The reminder keeps its own copy of the palette; this fails when tokens.css moves on.
  func testReminderPaletteMatchesTheDesignTokens() throws {
    let css = try String(
      contentsOf: URL(fileURLWithPath: #filePath)
        .appendingPathComponent("../../../../../packages/design-system/src/tokens.css")
        .standardized, encoding: .utf8)
    let blocks = css.components(separatedBy: ".dark {")
    func token(_ name: String, dark: Bool) -> [Double] {
      let line = blocks[dark ? 1 : 0].components(separatedBy: "\n")
        .first { $0.contains("--\(name):") }!
      let hsl = line.split(separator: ":")[1].split(separator: " ")
        .compactMap { Double($0.trimmingCharacters(in: CharacterSet(charactersIn: "%;"))) }
      let (h, s, l) = (hsl[0], hsl[1] / 100, hsl[2] / 100)
      let c = (1 - abs(2 * l - 1)) * s
      return [0.0, 8, 4].map { n in
        let k = (n + h / 30).truncatingRemainder(dividingBy: 12)
        return l - c / 2 * max(-1, min(k - 3, 9 - k, 1))
      }
    }
    for (brand, dark) in [(Brand.paper, false), (Brand.night, true)] {
      for (color, name) in [
        (brand.surface, "app-floating-panel"), (brand.line, "border"), (brand.ink, "foreground"),
        (brand.muted, "muted-foreground"), (brand.accent, "primary"),
        (brand.accentHover, "primary-hover"), (brand.onAccent, "primary-foreground"),
      ] {
        let want = token(name, dark: dark)
        let got = [color.redComponent, color.greenComponent, color.blueComponent]
        for (a, b) in zip(got, want) {
          XCTAssertEqual(Double(a), b, accuracy: 1.5 / 255, "\(dark ? "night" : "paper") \(name)")
        }
      }
    }
  }

  func testReminderButtonsAreLabelledAndAnswerTheAccessibilityPress() {
    for (label, expected) in [
      ("Dismiss", "dismiss:event-1"), ("Join and record", "accept:event-1"),
    ] {
      bridgeCalls = []
      let notification = makeNotification(
        index: 0, key: "event-1", source: .calendarEvent(eventId: "e1"),
        actionLabel: "Join and record")
      let view = manager.createNotificationView(notification: notification)
      let buttons = allSubviews(view).compactMap { $0 as? NotificationButton }
      XCTAssertEqual(buttons.map(\.title), ["Dismiss", "Join and record"])
      XCTAssertEqual(
        buttons.compactMap { $0.accessibilityLabel() }, ["Dismiss", "Join and record"])
      XCTAssertTrue(
        allSubviews(view).contains { ($0 as? NSTextField)?.accessibilityLabel() == "Title" })
      let button = buttons.first { $0.title == label }!
      button.layout()
      XCTAssertEqual(button.layer?.cornerRadius, Brand.controlRadius)
      XCTAssertTrue(button.accessibilityPerformPress())
      XCTAssertEqual(bridgeCalls, [expected])
    }
  }

  private func allSubviews(_ view: NSView) -> [NSView] {
    view.subviews + view.subviews.flatMap(allSubviews)
  }

  private func makeNotification(
    index: Int, key: String? = nil, source: NotificationSource? = nil, actionLabel: String? = nil
  ) -> NotificationInstance {
    let payload = NotificationPayload(
      key: key ?? "notification-\(index)",
      title: "Title",
      message: "Message",
      timeoutSeconds: 0,
      source: source,
      startTime: nil,
      participants: nil,
      eventDetails: nil,
      actionLabel: actionLabel,
      actionVariant: nil,
      action: nil,
      actionMenu: nil,
      options: nil,
      footer: nil,
      icon: nil
    )
    return NotificationInstance(
      payload: payload,
      panel: NSPanel(),
      clickableView: ClickableView(frame: .zero),
      creationIndex: index
    )
  }

  private func resetManager() {
    for notification in manager.activeNotifications.values {
      notification.panel.close()
    }
    manager.activeNotifications.removeAll()
    manager.hoverStates.removeAll()
    manager.stopMouseMonitorsIfNeeded()
    manager.stopNativeNotificationMonitorIfNeeded()
  }
}
