import Flutter
import Metal
import Testing
import UIKit
@testable import Runner

struct RunnerTests {

  @MainActor @Test
  func terminalUsesAMetalLayer() {
    let frame = CGRect(x: 0, y: 0, width: 390, height: 480)
    let view = TerminalFactory().create(withFrame: frame, viewIdentifier: 1, arguments: 0)
    #expect(view.view().layer is CAMetalLayer)
    #expect(!view.view().isUserInteractionEnabled)
  }

}
