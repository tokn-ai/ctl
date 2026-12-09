use crate::{
  CONNECT_TIMEOUT, LOCAL_CONTROL_CONTRACT_V1_1_4, LocalControlClientError,
  LocalControlClientMessage, LocalControlCodecError, LocalControlServerMessage, connect,
  control_socket_path, local_control_response_name, negotiate_local_control,
  read_local_control_frame, write_local_control_frame,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::time::timeout;

/// Count of complete frames and their encoded size, including length prefixes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameCount {
  pub frames: u64,
  pub bytes: u64,
}

/// Cumulative traffic observed on a daemon's data endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameStatistics {
  pub uptime_ms: u64,
  pub received: BTreeMap<String, FrameCount>,
  pub sent: BTreeMap<String, FrameCount>,
  pub checkpoint_reasons: BTreeMap<String, u64>,
  pub repeated_history_pages: u64,
  pub repeated_history_payload_bytes: u64,
}

/// Reads frame statistics over the existing owner-only control endpoint.
///
/// Pass the selected data socket path. The operation does not start a daemon.
///
/// # Errors
/// Returns errors for inaccessible or unsupported control endpoints, timeouts,
/// or an invalid response.
pub async fn request_frame_statistics(
  socket_path: &Path,
) -> Result<FrameStatistics, LocalControlClientError> {
  let control = control_socket_path(socket_path).map_err(LocalControlCodecError::Io)?;
  timeout(CONNECT_TIMEOUT, async {
    let stream = connect(&control)
      .await
      .map_err(LocalControlCodecError::Io)?;
    request_on_stream(stream).await
  })
  .await
  .map_err(|_| LocalControlClientError::FrameStatisticsTimeout)?
}

async fn request_on_stream<S>(mut stream: S) -> Result<FrameStatistics, LocalControlClientError>
where
  S: AsyncRead + AsyncWrite + Unpin,
{
  let (version, _) = negotiate_local_control(&mut stream).await?;
  if version < LOCAL_CONTROL_CONTRACT_V1_1_4 {
    return Err(LocalControlClientError::FrameStatisticsUnsupported);
  }
  write_local_control_frame(&mut stream, &LocalControlClientMessage::GetFrameStatistics).await?;
  match read_local_control_frame(&mut stream).await? {
    Some(LocalControlServerMessage::FrameStatistics { statistics }) => Ok(statistics),
    Some(LocalControlServerMessage::Error { code, message }) => {
      Err(LocalControlClientError::Server { code, message })
    }
    Some(response) => Err(LocalControlClientError::UnexpectedResponse {
      expected: "frame_statistics",
      actual: local_control_response_name(&response),
    }),
    None => Err(LocalControlClientError::UnexpectedResponse {
      expected: "frame_statistics",
      actual: "end_of_stream",
    }),
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::{LOCAL_CONTROL_CONTRACT_V1_1_3, local_control_offer, local_control_protocol_info};
  use ctl_core::{component::ProtocolInfo, protocol::ProtocolVersion};
  use tokio::io::DuplexStream;

  async fn accept_handshake(
    stream: &mut DuplexStream,
    version: ProtocolVersion,
    info: ProtocolInfo,
  ) {
    assert_eq!(
      read_local_control_frame(stream).await.unwrap(),
      Some(LocalControlClientMessage::Handshake {
        protocol: local_control_offer(),
      })
    );
    write_local_control_frame(
      stream,
      &LocalControlServerMessage::HandshakeAccepted {
        protocol_version: version,
        protocols: vec![info],
        restart_supported: true,
        build: None,
        data_protocol_version: None,
        managed_sessions_supported: false,
      },
    )
    .await
    .unwrap();
  }

  #[tokio::test]
  async fn gets_frame_statistics_on_the_negotiated_contract() {
    let (client, mut server) = tokio::io::duplex(4096);
    let expected = FrameStatistics {
      uptime_ms: 37,
      received: BTreeMap::from([(
        "request_checkpoint".into(),
        FrameCount {
          frames: 2,
          bytes: 66,
        },
      )]),
      sent: BTreeMap::from([(
        "checkpoint".into(),
        FrameCount {
          frames: 2,
          bytes: 111,
        },
      )]),
      checkpoint_reasons: BTreeMap::from([("client_request".into(), 2)]),
      repeated_history_pages: 1,
      repeated_history_payload_bytes: 97,
    };
    let owner = async {
      accept_handshake(
        &mut server,
        LOCAL_CONTROL_CONTRACT_V1_1_4,
        local_control_protocol_info(),
      )
      .await;
      assert_eq!(
        read_local_control_frame(&mut server).await.unwrap(),
        Some(LocalControlClientMessage::GetFrameStatistics),
      );
      write_local_control_frame(
        &mut server,
        &LocalControlServerMessage::FrameStatistics {
          statistics: expected.clone(),
        },
      )
      .await
      .unwrap();
    };
    let (result, ()) = timeout(CONNECT_TIMEOUT, async {
      tokio::join!(request_on_stream(client), owner)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap(), expected);
  }

  #[tokio::test]
  async fn skips_the_request_when_the_daemon_negotiates_an_older_contract() {
    let (client, mut server) = tokio::io::duplex(4096);
    let version = LOCAL_CONTROL_CONTRACT_V1_1_3;
    let owner = async {
      accept_handshake(
        &mut server,
        version,
        ProtocolInfo::new("ctmux_control", 3, version, &[version]),
      )
      .await;
      assert_eq!(
        read_local_control_frame::<_, LocalControlClientMessage>(&mut server)
          .await
          .unwrap(),
        None
      );
    };
    let (result, ()) = timeout(CONNECT_TIMEOUT, async {
      tokio::join!(request_on_stream(client), owner)
    })
    .await
    .unwrap();
    assert!(matches!(
      result,
      Err(LocalControlClientError::FrameStatisticsUnsupported)
    ));
  }
}
