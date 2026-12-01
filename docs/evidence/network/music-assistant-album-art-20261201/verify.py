# ABOUTME: Reproduce Music Assistant's interrupted same-album artwork update in its pinned image.
# ABOUTME: Exercise its real scheduler and Sendspin roles with generated media and a recording transport.
# Run the command in README.md. This throwaway fixture contacts no services.
import asyncio
import inspect
import io
import threading
import textwrap
from importlib.metadata import version
import time
from types import SimpleNamespace as N
from PIL import Image
from music_assistant.mass import MusicAssistant
from music_assistant.providers.sendspin.player import PlaybackState, PlayerMedia, SendspinPlayer
from aiosendspin.server.roles.metadata.group import MetadataGroupRole
from aiosendspin.server.roles.artwork.group import ArtworkGroupRole
from aiosendspin.server.roles.artwork.v1 import ArtworkV1Role
from aiosendspin.models.artwork import ArtworkChannel
from aiosendspin.models.types import ArtworkSource, PictureFormat

class SocketSink:
    def __init__(self, group):
        self.group = group
        self._server = group._server
        self.connection = True
        self.info = N(artwork_support=None)
        self.wire = []
        self.when_cleared = None
    def send_binary(self, data, **kwargs):
        if data[1] == 2:
            announced = int.from_bytes(data[-4:], 'big')
            self.wire.append(announced)
            if announced == 0 and self.when_cleared:
                asyncio.get_running_loop().call_soon(self.when_cleared)
    async def wait_role_drained(self, family):
        await asyncio.sleep(0)

class Group:
    def __init__(self):
        self._server = N(clock=N(now_us=lambda: time.monotonic_ns() // 1000))
        self.art = ArtworkGroupRole(self)
        self.metadata = MetadataGroupRole(self)
    def group_role(self, family):
        return {'artwork': self.art, 'metadata': self.metadata}.get(family)
    def _signal_event(self, event):
        pass

class AlbumFiles:
    def __init__(self):
        buf = io.BytesIO()
        Image.new("RGB", (96,96), (220,100,25)).save(buf, format='PNG')
        self.data = buf.getvalue()
        self.fetches = 0
    async def get_thumbnail(self, url, provider):
        self.fetches += 1
        return self.data

class FixturePlayer(SendspinPlayer):
    available = True
    synced_to = None
    player_id = 'fixture-listener'

    @property
    def state(self):
        return self.fixture_state

async def probe(interrupt, patched):
    group = Group()
    sink = SocketSink(group)
    member = ArtworkV1Role(sink)
    member._channels = [ArtworkChannel(source=ArtworkSource.ALBUM, format=PictureFormat.PNG,
                                       width=96, height=96)]
    # Start with a connected role and a negotiated album channel.
    member._stream_started = True
    group.art._members.append(member)
    player = object.__new__(FixturePlayer)
    player.api = sink
    player._metadata_lock = asyncio.Lock()
    files = AlbumFiles()
    scheduler = object.__new__(MusicAssistant)
    scheduler.loop = asyncio.get_running_loop()
    scheduler.loop_thread_id = threading.get_ident()
    scheduler._tracked_tasks = {}
    scheduler.metadata = files
    player.mass = scheduler
    task_id = f'sendspin_metadata_{player.player_id}'
    url = 'generated-cover-A'
    def track(uri, title, cover_url=url, album='Fixture Album'):
        return PlayerMedia(uri=uri, title=title, artist="Fixture Artist", album=album,
                           image_url=cover_url, elapsed_time=1.0, duration=60)
    tasks = []
    def change(media):
        player.fixture_state = N(current_media=media,playback_state=PlaybackState.PLAYING if media else PlaybackState.IDLE)
        player.on_player_media_updated()
        tasks.append(scheduler._tracked_tasks[task_id])

    change(track('fixture:one','Track One'))
    await tasks[0]
    await member._transfer_task
    assert group.metadata.metadata.title == 'Track One'
    assert len(sink.wire) == 1 and sink.wire[0] > 0 and group.art.get_album_artwork() is not None
    change_two = lambda: change(track('fixture:two','Track Two'))
    if interrupt:
        # Model the next real media callback arriving just after the clear is issued.
        sink.when_cleared = change_two
    change(None)
    try:
        await tasks[1]
    except asyncio.CancelledError:
        assert interrupt
    if not interrupt:
        await member._transfer_task
        change_two()
    assert len(tasks) == 3
    await tasks[2]
    await member._transfer_task
    has_cover = group.art.get_album_artwork() is not None
    print('candidate', patched, 'overlap', interrupt, 'title', group.metadata.metadata.title,
          'advertises_cover_url', group.metadata.metadata.artwork_url == url,
          'server_has_cover', has_cover, 'wire_image_sizes', sink.wire, 'file_fetches',files.fetches)
    assert tasks[1].cancelled() == interrupt
    assert group.metadata.metadata.title == 'Track Two'
    assert group.metadata.metadata.artwork_url == url
    assert sink.wire == ([273, 0] if interrupt and not patched else [273, 0, 273])
    assert has_cover == (patched or not interrupt)
    sink.when_cleared = None
    group.art.send_current_artwork(member)
    await asyncio.gather(*group.art._replay_tasks[member].values())
    await member._transfer_task
    assert sink.wire[-1] == (273 if has_cover else 0)
    print('  same group explicit channel replay size', sink.wire[-1])

    if not has_cover:
        change(track('fixture:three', 'Track Three', 'generated-cover-B', 'Other Album'))
        await tasks[-1]
        await member._transfer_task
        change_two()
        await tasks[-1]
        await member._transfer_task
        assert sink.wire[-2:] == [273, 273] and group.metadata.metadata.title == 'Track Two'
        print('  switched to a different cover and back: both images sent')

def install_in_memory_candidate():
    clear = SendspinPlayer._clear_current_media_metadata
    source = textwrap.dedent(inspect.getsource(clear))
    reset = '    self.last_sent_artwork_url = None\n    self.last_sent_artist_artwork_url = None\n'
    first_setter = '    if (artwork_role := self._artwork_role) is not None:\n'
    assert source.count(reset) == 1 and source.count(first_setter) == 1
    source = source.replace(reset,'').replace(first_setter,reset + first_setter)
    namespace = dict(clear.__globals__)
    exec(compile(source, '<disposable-cache-invalidation-candidate>', 'exec'), namespace)
    SendspinPlayer._clear_current_media_metadata = namespace[clear.__name__]

async def main():
    print('aiosendspin',version('aiosendspin'),'music-assistant',version('music-assistant'))
    await probe(False,False)
    await probe(True,False)
    install_in_memory_candidate()
    await probe(False,True)
    await probe(True,True)
asyncio.run(main())
