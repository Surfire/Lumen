import Combine
import Foundation
import IOKit.ps

/// Tracks macOS battery power, Low Power Mode, and thermal pressure using OS notifications
/// (zero background polling) so Lumen can pace background indexing and timer wakeups.
@MainActor
final class PowerStateMonitor: ObservableObject {
    @Published private(set) var isOnBattery: Bool
    @Published private(set) var isLowPowerMode: Bool
    @Published private(set) var thermalState: ProcessInfo.ThermalState
    @Published private(set) var allowHeavyWorkOnBattery: Bool = false

    private var observers: [NSObjectProtocol] = []
    private var powerSourceRunLoopSource: CFRunLoopSource?
    private let observingSystem: Bool

    init(observeSystem: Bool = true) {
        self.observingSystem = observeSystem
        if observeSystem {
            self.isOnBattery = Self.readBatteryPower()
            self.isLowPowerMode = ProcessInfo.processInfo.isLowPowerModeEnabled
            self.thermalState = ProcessInfo.processInfo.thermalState
            startObserving()
        } else {
            self.isOnBattery = false
            self.isLowPowerMode = false
            self.thermalState = .nominal
        }
    }

    deinit {
        if let source = powerSourceRunLoopSource {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .defaultMode)
        }
        for observer in observers {
            NotificationCenter.default.removeObserver(observer)
        }
    }

    var shouldDeferHeavyBackgroundWork: Bool {
        Self.shouldDeferHeavyWork(
            onBattery: isOnBattery,
            lowPowerMode: isLowPowerMode,
            thermalState: thermalState,
            allowHeavyOnBattery: allowHeavyWorkOnBattery
        )
    }

    var isPausedForBatteryOnly: Bool {
        isOnBattery && !isLowPowerMode && thermalState != .serious && thermalState != .critical && !allowHeavyWorkOnBattery
    }

    func setAllowHeavyWorkOnBattery(_ allow: Bool) {
        let next = allow && isOnBattery
        if allowHeavyWorkOnBattery != next {
            allowHeavyWorkOnBattery = next
        }
    }

    var clipboardCadence: (interval: TimeInterval, tolerance: TimeInterval) {
        Self.clipboardCadence(onBattery: isOnBattery, lowPowerMode: isLowPowerMode)
    }

    var semanticIdleTimeoutSeconds: TimeInterval {
        Self.semanticIdleSeconds(
            physicalMemory: ProcessInfo.processInfo.physicalMemory,
            onBattery: isOnBattery,
            lowPowerMode: isLowPowerMode
        )
    }

    func stop() {
        if let source = powerSourceRunLoopSource {
            CFRunLoopRemoveSource(CFRunLoopGetMain(), source, .defaultMode)
            powerSourceRunLoopSource = nil
        }
        for observer in observers {
            NotificationCenter.default.removeObserver(observer)
        }
        observers.removeAll()
    }

    func applySyntheticState(onBattery: Bool, lowPowerMode: Bool, thermalState: ProcessInfo.ThermalState) {
        if isOnBattery != onBattery { isOnBattery = onBattery }
        if isLowPowerMode != lowPowerMode { isLowPowerMode = lowPowerMode }
        if self.thermalState != thermalState { self.thermalState = thermalState }
        if !onBattery && allowHeavyWorkOnBattery {
            allowHeavyWorkOnBattery = false
        }
    }

    static func shouldDeferHeavyWork(
        onBattery: Bool,
        lowPowerMode: Bool,
        thermalState: ProcessInfo.ThermalState,
        allowHeavyOnBattery: Bool = false
    ) -> Bool {
        lowPowerMode || thermalState == .serious || thermalState == .critical || (onBattery && !allowHeavyOnBattery)
    }

    static func shouldDeferHeavyWork(lowPowerMode: Bool, thermalState: ProcessInfo.ThermalState) -> Bool {
        shouldDeferHeavyWork(onBattery: false, lowPowerMode: lowPowerMode, thermalState: thermalState, allowHeavyOnBattery: false)
    }

    static func clipboardCadence(onBattery: Bool, lowPowerMode: Bool) -> (interval: TimeInterval, tolerance: TimeInterval) {
        if lowPowerMode { return (1.5, 0.5) }
        if onBattery { return (1.0, 0.35) }
        return (0.75, 0.25)
    }

    static func semanticIdleSeconds(physicalMemory: UInt64, onBattery: Bool, lowPowerMode: Bool) -> TimeInterval {
        if lowPowerMode { return 60 }
        if onBattery { return 90 }
        return physicalMemory <= 10 * 1024 * 1024 * 1024 ? 120 : 300
    }

    static func readBatteryPower() -> Bool {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
              let type = IOPSGetProvidingPowerSourceType(info)?.takeUnretainedValue() as String?
        else { return false }
        return type == kIOPSBatteryPowerValue
    }

    private func startObserving() {
        let center = NotificationCenter.default
        let lowPowerObserver = center.addObserver(
            forName: Notification.Name.NSProcessInfoPowerStateDidChange,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.refresh() }
        }
        let thermalObserver = center.addObserver(
            forName: ProcessInfo.thermalStateDidChangeNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.refresh() }
        }
        observers = [lowPowerObserver, thermalObserver]

        let context = Unmanaged.passUnretained(self).toOpaque()
        if let source = IOPSNotificationCreateRunLoopSource({ rawContext in
            guard let rawContext else { return }
            let monitor = Unmanaged<PowerStateMonitor>.fromOpaque(rawContext).takeUnretainedValue()
            MainActor.assumeIsolated { monitor.refresh() }
        }, context)?.takeRetainedValue() {
            CFRunLoopAddSource(CFRunLoopGetMain(), source, .defaultMode)
            powerSourceRunLoopSource = source
        }
    }

    private func refresh() {
        guard observingSystem else { return }
        let battery = Self.readBatteryPower()
        let lowPower = ProcessInfo.processInfo.isLowPowerModeEnabled
        let thermal = ProcessInfo.processInfo.thermalState
        if isOnBattery != battery { isOnBattery = battery }
        if isLowPowerMode != lowPower { isLowPowerMode = lowPower }
        if thermalState != thermal { thermalState = thermal }
        if !battery && allowHeavyWorkOnBattery {
            allowHeavyWorkOnBattery = false
        }
    }
}
