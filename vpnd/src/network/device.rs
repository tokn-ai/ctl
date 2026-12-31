use std::pin::Pin;
use std::task::{Context, Poll};

use ts_netstack_smoltcp::{
  WakingPipe, WakingPipeDev,
  netcore::AsyncWakeDevice,
  smoltcp::{
    phy::{Device, DeviceCapabilities, Medium},
    time::Instant,
  },
};

/// A bounded packet queue must apply backpressure *before* allocating a
/// transmit token. The stock token blocks the runtime thread on a full pipe.
pub(super) struct PacketDevice(WakingPipeDev);

impl PacketDevice {
  pub(super) fn new(pipe: WakingPipe, mtu: usize) -> Self {
    Self(WakingPipeDev {
      pipe,
      medium: Medium::Ip,
      mtu,
    })
  }
}

impl Device for PacketDevice {
  type RxToken<'a> = <WakingPipeDev as Device>::RxToken<'a>;
  type TxToken<'a> = <WakingPipeDev as Device>::TxToken<'a>;

  fn receive(&mut self, now: Instant) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
    if self.0.pipe.tx.tx_ready() {
      self.0.receive(now)
    } else {
      None
    }
  }

  fn transmit(&mut self, now: Instant) -> Option<Self::TxToken<'_>> {
    if self.0.pipe.tx.tx_ready() {
      self.0.transmit(now)
    } else {
      None
    }
  }

  fn capabilities(&self) -> DeviceCapabilities {
    self.0.capabilities()
  }
}

impl AsyncWakeDevice for PacketDevice {
  fn poll_rx(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
    Pin::new(&mut self.0).poll_rx(cx)
  }

  fn poll_tx(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
    Pin::new(&mut self.0).poll_tx(cx)
  }
}
