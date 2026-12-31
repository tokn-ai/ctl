// Package main builds a C archive for vpnd. No Go executable or local API
// endpoint is needed. Only the numeric cgo handles cross the language boundary.
package main

/*
#include <stdint.h>
#include <stddef.h>

typedef void (*vpnd_callback)(void *, uintptr_t, const char *, size_t, const void *, size_t, int);

static inline void complete(vpnd_callback fn, void *state, uintptr_t handle,
    const char *addr, size_t addrLen, const void *data, size_t len, int ok) {
    fn(state, handle, addr, addrLen, data, len, ok);
}
*/
import "C"

import (
	"errors"
	"io"
	"runtime/cgo"
	"unsafe"
)

func main() {}

type result struct {
	resource io.Closer
	address  string
	data     []byte
}

//export vpnd_tsnet_request
func vpnd_tsnet_request(cb C.vpnd_callback, state unsafe.Pointer, id C.uintptr_t, method, addr *C.char, payload unsafe.Pointer, size C.int) {
	// Resolve the handle and copy all inputs while the Rust borrow is live.
	// After returning, the caller can drop the resource and unblock I/O.
	var resource io.Closer
	if id != 0 {
		resource = cgo.Handle(id).Value().(io.Closer)
	}
	op, address, data := C.GoString(method), C.GoString(addr), C.GoBytes(payload, size)
	go func() {
		r, err := request(resource, op, address, data)
		if err != nil {
			// Provider errors may contain secrets or a login URL.
			var message diagnostic
			if !errors.As(err, &message) {
				message = "Tailscale operation failed"
			}
			C.complete(cb, state, 0, nil, 0, unsafe.Pointer(unsafe.StringData(string(message))), C.size_t(len(message)), 0)
			return
		}
		var handle C.uintptr_t
		if r.resource != nil {
			handle = C.uintptr_t(cgo.NewHandle(r.resource))
		}
		// The callback consumes state exactly once, taking ownership of the
		// handle and copying the borrowed Go buffers before returning.
		C.complete(cb, state, handle, (*C.char)(unsafe.Pointer(unsafe.StringData(r.address))),
			C.size_t(len(r.address)), unsafe.Pointer(unsafe.SliceData(r.data)), C.size_t(len(r.data)), 1)
	}()
}

//export vpnd_tsnet_close
func vpnd_tsnet_close(id C.uintptr_t) {
	h := cgo.Handle(id)
	resource := h.Value().(io.Closer)
	h.Delete()
	resource.Close()
}
