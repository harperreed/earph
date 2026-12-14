// ABOUTME: Presents connection facts and signal information for the current Music Assistant session.
// ABOUTME: Embeds the same session-bound signal report used by the compact player's Signal control.
import SwiftUI

struct ListenerInspector: View {
    let actions: NativeActions

    let palette: ListenerPalette
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var expanded = false

    var body: some View {
        let snapshot = actions.snapshot
        let reading = ListenerReadings(snapshot)
        let live = snapshot?.listenerServerStreaming == true
        let solid = reduceTransparency || contrast == .increased
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                HStack(spacing: 10) {
                    Text("Signal").font(.system(size: 16, weight: .semibold)).accessibilityAddTraits(.isHeader)
                    Text(reading.status).font(.system(size: 11, weight: .medium)).foregroundStyle(palette.accent.color)
                        .padding(.horizontal, 9).padding(.vertical, 5)
                        .background(palette.accent.color.opacity(0.16), in: Capsule())
                }
                if live {
                    path(reading)
                    if let meter = reading.meter {
                        ListenerSpectrum(meter: meter, palette: palette)
                    } else {
                        Text("No live meter reading for this stream.").foregroundStyle(palette.secondary.color)
                    }
                    HStack(spacing: 7) {
                        statistic("Timing", reading.timingError)
                        statistic("Drift", reading.drift)
                        statistic("Late chunks", reading.lateChunks.map(String.init))
                        statistic("Underruns", reading.underruns.map(String.init))
                    }.help("Timing shows scheduling error. Drift tracks change since the last anchor. Counts cover this connection.")
                } else {
                    Text("Play a track in Music Assistant to see its signal path.").foregroundStyle(palette.secondary.color)
                    if let snapshot { session(snapshot) }
                }
                if live, let snapshot {
                    DisclosureGroup("Technical details", isExpanded: $expanded) {
                        VStack(alignment: .leading, spacing: 16) {
                            session(snapshot)
                            ListenerSignal(actions: actions, embedded: true)
                        }.padding(.top, 12)
                    }.font(.callout)
                }
            }.padding(20).frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(height: live ? 562 : 264)
        .foregroundStyle(palette.text.color)
        .background {
            if !solid { Rectangle().fill(.ultraThinMaterial) }
            palette.pop.color.opacity(solid ? 1 : 0.86)
        }
        .accessibilityIdentifier("listener-inspector")
    }

    private func path(_ reading: ListenerReadings) -> some View {
        let state = actions.snapshot?.state ?? .null
        let outputName = actions.snapshot?.listenerOutputName ?? "Output"
        let changed = reading.resampled
        return VStack(alignment: .leading, spacing: 10) {
            Text("SIGNAL PATH").font(.system(size: 11, weight: .semibold)).tracking(1).foregroundStyle(palette.tertiary.color)
            VStack(spacing: 0) {
                row("Source", reading.original ?? "Original format not supplied")
                row("Server", reading.server, warning: state["sendspin_playback"]["server_muted"].bool)
                row("Stream", reading.format.map { "Sendspin · " + $0 } ?? "Sendspin", known: reading.format != nil)
                row("This Mac", changed ? "Resampled to " + (reading.output ?? "unknown") : reading.output ?? "No output format",
                    warning: changed || reading.clipped, known: reading.output != nil)
                row("Output", outputName, last: true)
                if reading.clipped { Text("Clipping detected in the current DSP graph.").font(.caption).padding(.bottom, 8) }
            }.padding(.horizontal, 12)
                .background(palette.text.color.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
            Text("Output shows the selected device. Its hardware rate and server processing are unconfirmed.")
                .font(.caption).foregroundStyle(palette.tertiary.color).fixedSize(horizontal: false, vertical: true)
        }
    }

    @ViewBuilder private func row(_ name: String, _ value: String, warning: Bool = false, known: Bool = false, last: Bool = false) -> some View {
        HStack {
            Text(name).font(.system(size: 13)).fixedSize()
            Spacer(minLength: 4)
            Text(value).font(.system(size: 12, design: .monospaced)).foregroundStyle(palette.secondary.color)
                .lineLimit(1).truncationMode(.middle).help(value)
            if warning {
                Image(systemName: "exclamationmark.circle").foregroundStyle(palette.accent.color)
            } else if known {
                Image(systemName: "checkmark").foregroundStyle(palette.accent.color).accessibilityLabel("Format reported")
            }
        }.frame(height: 30).accessibilityElement(children: .combine)
        if !last { Rectangle().fill(palette.text.color.opacity(0.14)).frame(height: 0.5) }
    }

    private func statistic(_ name: String, _ value: String?) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(name).font(.system(size: 11)).foregroundStyle(palette.tertiary.color)
            Text(value ?? "—").font(.system(size: 13, design: .monospaced)).minimumScaleFactor(0.7)
        }
        .lineLimit(1).padding(8).frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.surface2.color, in: RoundedRectangle(cornerRadius: 9))
        .accessibilityElement(children: .combine)
    }

    private func session(_ snapshot: NativeSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Session").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
            Grid(alignment: .leading, horizontalSpacing: 12, verticalSpacing: 6) {
                fact("Source", "Music Assistant")
                if let server = snapshot.root["paired_setup"]["owned_target"]["server"].string,
                   let host = URLComponents(string: server)?.host {
                    fact("Server", host)
                }
                fact("Protocol", "Sendspin")
                fact("State", snapshot.listenerConnectionLabel)
                let upstream = snapshot.state["sendspin_playback"]["upstream"]
                if snapshot.flag("connected"), snapshot.hasServerQueue, upstream["controller"].bool {
                    let commands = upstream["commands"].array.compactMap { $0.string?.capitalized }
                    if !commands.isEmpty { fact("Controls", commands.joined(separator: " · ")) }
                }
            }
            .font(.callout)
        }
        .textSelection(.enabled)
    }

    private func fact(_ name: String, _ value: String) -> some View {
        GridRow {
            Text(name).foregroundStyle(.secondary)
            Text(value).fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

private struct ListenerSpectrum: View {
    let meter: ListenerMeter
    let palette: ListenerPalette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private func scale(_ db: Int) -> CGFloat { max(0, CGFloat(db + 72) / 72) }

    var body: some View {
        VStack(spacing: 9) {
            HStack {
                Text(reduceMotion ? "LEVELS" : "LIVE SPECTRUM").fontWeight(.semibold).tracking(1)
                Spacer()
                Text("Pre-DAC · dBFS").monospaced()
            }.font(.system(size: 11)).foregroundStyle(palette.tertiary.color)
            if !reduceMotion {
                GeometryReader { area in
                    HStack(alignment: .bottom, spacing: 2) {
                        ForEach(meter.bands.indices, id: \.self) { index in
                            RoundedRectangle(cornerRadius: 1.5).fill(palette.accent.color)
                                .frame(height: area.size.height * scale(meter.bands[index]))
                        }
                    }.frame(maxHeight: .infinity, alignment: .bottom)
                        .animation(.linear(duration: 0.12), value: meter.bands)
                }.frame(height: 70).accessibilityHidden(true)
                HStack {
                    Text("20")
                    Spacer()
                    Text("100")
                    Spacer()
                    Text("1k")
                    Spacer()
                    Text("5k")
                    Spacer()
                    Text("20k Hz")
                }.font(.system(size: 10, design: .monospaced)).foregroundStyle(palette.tertiary.color)
            }
            channel(0, "L")
            channel(1, "R")
        }
    }

    private func channel(_ index: Int, _ name: String) -> some View {
        let rms = meter.rms[index], peak = meter.peak[index]
        return HStack(spacing: 10) {
            Text(name)
            GeometryReader { area in
                ZStack(alignment: .leading) {
                    Capsule().fill(palette.track.color).frame(height: 6)
                    Capsule().fill(palette.secondary.color).frame(width: area.size.width * scale(rms), height: 6)
                    Rectangle().fill(palette.accent.color).frame(width: 2, height: 12)
                        .offset(x: max(0, (area.size.width - 2) * scale(peak)))
                }.animation(reduceMotion ? nil : .linear(duration: 0.12), value: rms)
            }.frame(height: 12)
            Text("\(peak) pk · \(rms) rms").frame(width: 135, alignment: .trailing)
        }
        .font(.system(size: 11, design: .monospaced))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(index == 0 ? "Left channel" : "Right channel")
        .accessibilityValue("Peak \(peak), RMS \(rms) dBFS")
    }
}
