"""Record a single immovable PulseAudio source using the host's libpulse ABI.

parec does not expose PA_STREAM_DONT_MOVE. Without it, PulseAudio can move
an output-monitor recording to the default microphone when a sink disappears.
"""
import ctypes as c
import os
import signal
import sys


class SampleSpec(c.Structure):
  _fields_ = [("format", c.c_int), ("rate", c.c_uint32), ("channels", c.c_uint8)]


class BufferAttr(c.Structure):
  _fields_ = [(key, c.c_uint32) for key in
              ("maxlength", "tlength", "prebuf", "minreq", "fragsize")]


def record():
  # A paused monitor can wait indefinitely without writing to its closed pipe.
  # Bind its lifetime to the agent even if the agent is killed abruptly.
  libc = c.CDLL(None, use_errno=True)
  if libc.prctl(1, signal.SIGTERM, 0, 0, 0) != 0:  # PR_SET_PDEATHSIG
    raise OSError(os.strerror(c.get_errno()))
  if os.getppid() != int(sys.argv[5]):
    return
  pulse = c.CDLL("libpulse.so.0")

  def bind(name, result, *arguments):
    fn = getattr(pulse, "pa_" + name)
    fn.argtypes, fn.restype = arguments, result
    return fn

  ptr, string, integer = c.c_void_p, c.c_char_p, c.c_int
  mainloop = bind("mainloop_new", ptr)()
  api = bind("mainloop_get_api", ptr, ptr)(mainloop)
  context = bind("context_new", ptr, ptr, string)(api, b"ctream")
  errno = bind("context_errno", integer, ptr)
  strerror = bind("strerror", string, integer)
  iterate = bind("mainloop_iterate", integer, ptr, integer, ptr)

  def check(result):
    if result < 0:
      raise OSError(strerror(errno(context)).decode())

  def pump():
    check(iterate(mainloop, 1, None))

  def wait_ready(get_state, handle, ready):
    while get_state(handle) < ready:
      pump()
    if get_state(handle) != ready:
      check(-1)

  check(bind("context_connect", integer, ptr, string, integer, ptr)(context, None, 0, None))
  wait_ready(bind("context_get_state", integer, ptr), context, 4)  # PA_CONTEXT_READY

  props = bind("proplist_new", ptr)()
  set_property = bind("proplist_sets", integer, ptr, string, string)
  for key in (b"node.dont-fallback", b"node.dont-reconnect", b"node.dont-move"):
    check(set_property(props, key, b"true"))  # WirePlumber link policy
  rate, channels, fragment = map(int, sys.argv[2:5])
  spec = SampleSpec(3, rate, channels)  # PA_SAMPLE_S16LE
  stream = bind("stream_new_with_proplist", ptr, ptr, string, ptr, ptr, ptr)(
      context, b"Output monitor", c.byref(spec), None, props)
  if not stream:
    check(-1)
  direct_monitor = len(sys.argv) > 6
  if direct_monitor:
    check(bind("stream_set_monitor_stream", integer, ptr, c.c_uint32)(stream, int(sys.argv[6])))
  monitor = os.fsencode(sys.argv[1])
  attr = BufferAttr(-1, -1, -1, -1, fragment)
  # PA_STREAM_DONT_MOVE | PA_STREAM_ADJUST_LATENCY (pulse/def.h)
  check(bind("stream_connect_record", integer, ptr, string, ptr, integer)(
      stream, monitor, c.byref(attr), 0x0200 | 0x2000))
  state = bind("stream_get_state", integer, ptr)
  wait_ready(state, stream, 2)  # PA_STREAM_READY
  # PipeWire can report the playback node itself for a direct sink-input stream.
  if not direct_monitor and bind("stream_get_device_name", string, ptr)(stream) != monitor:
    raise OSError("PulseAudio did not connect to the requested output monitor")

  output = sys.stdout.buffer
  output.write(b"\x01")
  output.flush()
  available = bind("stream_readable_size", c.c_size_t, ptr)
  peek = bind("stream_peek", integer, ptr, c.POINTER(ptr), c.POINTER(c.c_size_t))
  drop = bind("stream_drop", integer, ptr)
  data, count = ptr(), c.c_size_t()
  while state(stream) == 2:
    size = available(stream)
    if size == c.c_size_t(-1).value:
      check(-1)
    if size == 0:
      pump()
      continue
    check(peek(stream, c.byref(data), c.byref(count)))
    if count.value:
      # A null pointer with positive length represents a hole in a recording.
      output.write(c.string_at(data, count.value) if data else bytes(count.value))
      output.flush()
      check(drop(stream))
  # A sink input ending is normal. The application driver discovers its
  # remaining streams and keeps their monitors running.
  if not direct_monitor or errno(context) != 12:  # PA_ERR_KILLED
    check(-1)


try:
  record()
except BrokenPipeError:
  pass
except OSError as error:
  sys.exit("ctream audio monitor: " + str(error))
