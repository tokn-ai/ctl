import Flutter
import UIKit
import Metal

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
    guard let registrar = engineBridge.pluginRegistry.registrar(forPlugin: "CtlTerminal") else { return }
    let messenger = registrar.messenger()
    let keys = FlutterMethodChannel(
      name: "ai.tokn.ctl/device-keys", binaryMessenger: messenger,
      codec: FlutterStandardMethodCodec.sharedInstance(), taskQueue: messenger.makeBackgroundTaskQueue?()
    )
    keys.setMethodCallHandler(DeviceKeys.handle)
    let hosts = FlutterMethodChannel(name: "ai.tokn.ctl/hosts", binaryMessenger: registrar.messenger())
    hosts.setMethodCallHandler { call, result in
      switch call.method {
      case "load":
        result(UserDefaults.standard.string(forKey: "hosts"))
      case "save":
        UserDefaults.standard.set(call.arguments as? String, forKey: "hosts")
        result(nil)
      default:
        result(FlutterMethodNotImplemented)
      }
    }
    registrar.register(TerminalFactory(), withId: "ai.tokn.ctl/terminal")
  }
}

final class TerminalFactory: NSObject, FlutterPlatformViewFactory {
  func createArgsCodec() -> FlutterMessageCodec & NSObjectProtocol {
    FlutterStandardMessageCodec.sharedInstance()
  }

  func create(withFrame frame: CGRect, viewIdentifier viewId: Int64, arguments args: Any?) -> FlutterPlatformView {
    TerminalView(frame: frame, id: (args as? NSNumber)?.uint32Value ?? 0)
  }
}

private final class MetalView: UIView {
  override class var layerClass: AnyClass { CAMetalLayer.self }
}

private final class TerminalView: NSObject, FlutterPlatformView {
  private let content: MetalView
  private let id: UInt32
  private weak var errorLabel: UILabel?

  init(frame: CGRect, id: UInt32) {
    self.id = id
    self.content = MetalView(frame: frame)
    super.init()
    content.backgroundColor = UIColor(red: 15/255, green: 18/255, blue: 24/255, alpha: 1)
    content.isUserInteractionEnabled = false
    // Metal cannot submit work in the background. Keep the underlying SSH
    // viewer alive while the layer is unbound.
    let center = NotificationCenter.default
    center.addObserver(
      self, selector: #selector(pause), name: UIApplication.willResignActiveNotification, object: nil
    )
    center.addObserver(
      self, selector: #selector(resume), name: UIApplication.didBecomeActiveNotification, object: nil
    )
    if UIApplication.shared.applicationState == .active { resume() }
  }

  @objc private func pause() { _ = ctl_mobile_layer(id, nil) }

  @objc private func resume() {
    errorLabel?.removeFromSuperview()
    if !ctl_mobile_layer(id, Unmanaged.passUnretained(content.layer).toOpaque()) {
      let error = UILabel(frame: content.bounds)
      error.autoresizingMask = [.flexibleWidth, .flexibleHeight]
      error.text = "Could not attach the Metal surface"
      error.textAlignment = .center
      error.textColor = .white
      content.addSubview(error)
      errorLabel = error
    }
  }

  deinit {
    NotificationCenter.default.removeObserver(self)
    _ = ctl_mobile_layer(id, nil)
  }

  func view() -> UIView { content }
}
