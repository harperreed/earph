# Bounded UPnP protocol surface

`earph-network::upnp` supplies the wire layer and bounded event transport.
It grants no playback authority.
No existing owner, CLI, or desktop startup opens its listeners.
Core ownership and shared gain are qualified foundations.
The [Engine bridge](upnp-owner-execution.md) requires explicit library configuration.
Joint U5 interoperability remains a required gate.

The shared action table defines SOAP admission, ordered responses, and device/SCPD descriptions.
The surface declares MediaRenderer:1, AVTransport:1, RenderingControl:1, and ConnectionManager:1 under UDA1.0.
It omits SetNextAVTransportURI and all general administration operations.
It validates InstanceID=0, scalar types, Master channel, and Play speed=1 before queueing.
AVTransport and RenderingControl return their distinct invalid-instance faults, 718 and 702.
The nonseekable contract supplies Seek fault 710 and Next/Previous fault 711 after owner state validation.
Core supplies volume conversion, presets, and source ownership separately.
The wire descriptions and scalar validation share Core's volume limits.
The [shared projection](upnp-core-contract.md) supplies getters and complete event snapshots.

`DeviceIdentity::new` validates the stable UDN, friendly name, and public SERVER header.
The caller supplies truthful OS/version, UPnP/1.0, and product/version metadata.
`HttpSurface::bind` requires one concrete IPv4 address and an explicit port.
It rejects wildcard, multicast, and broadcast bind addresses.
The planned product default is port 24680; port 0 requests an explicit ephemeral fixture listener.
The actual bound address is observable through `local_addr`.
Discovery stays absent until `attach_discovery` accepts one endpoint for that exact listener.

The surface owns one Tokio runtime thread.
Its HTTP connections, discovery polling, timers, and shutdown share that thread.
`try_recv` delivers a bounded `PendingAction` without executing it.
Each ticket has a process-local request ordinal, peer address, deadline, and cancellation observation.
It provides no cryptographic controller identity or Core authority.
The bridge must capture the real Core envelope once and retain it for internal replay.
It must check grants, generations, revision, ownership, and deadline inside actual Core admission.
Independent SOAP requests are not deduplicated by body hashes.
`respond` encodes the actual bridge result and refuses canceled, expired, or stopped tickets.
No successful mutation response is synthesized before that result.
Missing or expired bridge delivery returns Action Failed, without manufacturing owner state.

The payload reservation is 8 MiB for one surface.
A 256 KiB resident reservation covers descriptions, discovery queues, protocol metadata, and task bookkeeping.
Each live connection/ticket shares one reservation from the remaining budget.
At most four such reservations can coexist.
A retained canceled ticket keeps its reservation until the bridge drains or drops it.
Queued payloads share their reservation; cloned handles do not create another allowance.
The typed queues hold at most fourteen ordinary and two lifecycle tickets.
At most three ordinary requests wait for bridge results, preserving the fourth admission for Stop.
Four incomplete incoming headers can occupy ingress until their five-second deadlines.
These bounds do not promise that Stop bypasses incomplete socket framing.

HTTP uses one request per connection and disables keep-alive and pipelining.
Headers are capped at 32 KiB and 64 fields.
Duplicate Content-Length, conflicting framing, and unsupported transfer codings reject before typed dispatch.
Exactly one syntactically valid Host is required before admission.
Decoded chunked bodies share the 256 KiB SOAP limit.
Headers and bodies each have an absolute five-second read deadline.
Responses have an additional bounded connection lifetime and a 512 KiB encoded limit.
The encoder computes escaped byte counts before allocating the output.
The XML layer accepts UTF-8 XML 1.0, depth 16, 32 attributes per element, and 8192 elements.
It rejects DTDs, external/custom entities, malformed escapes, duplicate arguments, and duplicate expanded attribute names.
Decoded URI and metadata arguments remain bounded at 8192 and 65536 bytes.
Opaque metadata is escaped on output, without interpreting DIDL content as authority.
Raw SOAP values stay out of generic Debug output and static fault descriptions.

SSDP uses stable UDN targets and the selected HTTP LOCATION.
It generates alive, byebye, and M-SEARCH response messages for the six declared targets.
Datagrams are capped at 2 KiB, with 32 scheduled messages and ten sends per rolling second.
The same rate bound covers advertisements and search replies.
MX is validated and clamped to five seconds, within UDA's permitted downward clamp.
Replies that cannot meet MX expire rather than arriving late.
Malformed searches are discarded without an error datagram.
Unusable reply addresses and port zero never enter the scheduler.
An individual UDP port refusal discards that reply while preserving HTTP and discovery.
A send that the network refuses for the moment discards that datagram in the same way.
Those errors are network or host unreachable, network down, address not available, permission denied, and interrupted.
An interface flap or a packet filter reject therefore cannot stop SOAP control and eventing.
A discarded alive message is not sent again before the next 15-minute advertisement; search replies continue.
Other socket errors stop the shared runtime, and the owner reports the retired listener.
Shutdown reports thread joining separately from the service error kind.
`from_bound` accepts owned selected-address UDP sockets and sends no unsolicited multicast.
The Linux multicast constructor binds the standard group/port, joins only the selected address, and disables IP_MULTICAST_ALL.
Its outbound socket binds the selected address and sets that same multicast interface.
TTL is explicit and bounded 1..255. The owner's `--renderer-discovery` option uses UDA's initial value, 4.
Acquisition failures do not trigger interface scans, wildcard binds, or another address.

On macOS, also supply `--renderer-interface-index INDEX` with the selected IPv4 address and discovery flag.
The owner checks the IPv4 address on that named interface before binding either UDP endpoint.
Both sockets set Darwin’s IP_BOUND_IF. The sender binds the chosen local address and sets IP_MULTICAST_IF.
The receiver binds the SSDP group and joins it with the selected IPv4 address.
Each received datagram needs IP_PKTINFO for that index and the SSDP multicast destination.
Missing or truncated kernel metadata and other arrivals cannot schedule a reply.
Other operating systems without a selected-interface implementation refuse multicast discovery.

A Mac loopback test checks real kernel packet information and an M-SEARCH reply.
Mac two-interface isolation and interoperability with external controllers need separate qualification.

GENA endpoints use Core subscription and callback authority through the explicit Engine bridge.
The [event adapter](upnp-network-execution.md) defines shared reservations, response FIN, sender cancellation, and joined completion.
Linux loopback tests exercise raw fragmented, chunked, oversized, ambiguous, slow, and canceled requests.
They also exercise real UDP discovery against the actual HTTP description listener.
They do not advertise onto a real LAN or establish controller interoperability.
Linux Music Assistant and GUPnP interoperability have a separate receipt. Physical-output qualification remains open.

The [Linux wire receipt](evidence/network/upnp-wire-linux-20261120.json) binds the frozen source and actual check results.

Primary contracts are [UDA1.0](https://upnp.org/specs/arch/UPnP-arch-DeviceArchitecture-v1.0.pdf),
[AVTransport:1](https://upnp.org/specs/av/UPnP-av-AVTransport-v1-Service.pdf),
[RenderingControl:1](https://upnp.org/specs/av/UPnP-av-RenderingControl-v1-Service.pdf),
and [ConnectionManager:1](https://upnp.org/specs/av/UPnP-av-ConnectionManager-v1-Service.pdf).
