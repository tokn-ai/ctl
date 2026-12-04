use crate::auth::SDP_LIMIT;
use std::io;
use webrtc::{
  api::media_engine::MIME_TYPE_H264,
  peer_connection::sdp::session_description::RTCSessionDescription,
  rtp_transceiver::{
    RTCPFeedback,
    rtp_codec::{RTCRtpCodecCapability, RTCRtpCodecParameters},
  },
};

fn invalid(message: impl Into<String>) -> io::Error {
  io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

pub(super) fn parse(text: &str) -> io::Result<(RTCSessionDescription, RTCRtpCodecParameters)> {
  if text.len() > SDP_LIMIT {
    return Err(invalid("WebRTC offer exceeds the signaling limit"));
  }
  let offer = RTCSessionDescription::offer(text.to_owned()).map_err(|e| invalid(e.to_string()))?;
  let sdp = offer.unmarshal().map_err(|e| invalid(e.to_string()))?;
  let video = sdp
    .media_descriptions
    .iter()
    .find(|m| m.media_name.media == "video");
  let data = sdp
    .media_descriptions
    .iter()
    .find(|m| m.media_name.media == "application");
  let (Some(video), Some(data)) = (video, data) else {
    return Err(invalid("offer requires video and data channels"));
  };
  if sdp.media_descriptions.len() != 2
    || video.media_name.formats.len() > 128
    || video.attribute("recvonly").is_none()
    || [video, data]
      .iter()
      .any(|m| m.media_name.port.value == 0 && m.attribute("bundle-only").is_none())
    || !data
      .media_name
      .formats
      .iter()
      .any(|f| f == "webrtc-datachannel")
    || data.attribute("sctp-port").is_none()
  {
    return Err(invalid(
      "offer requires one recvonly video track and one SCTP data transport",
    ));
  }
  let (codec, fmtp) = video
    .media_name
    .formats
    .iter()
    .filter_map(|s| s.parse().ok())
    .filter(|pt| *pt < 128)
    .filter_map(|pt| sdp.get_codec_for_payload_type(pt).ok())
    .filter(|c| c.name.eq_ignore_ascii_case("H264") && c.clock_rate == 90_000)
    .find_map(|c| answer_fmtp(&c.fmtp).map(|fmtp| (c, fmtp)))
    .ok_or_else(|| {
      invalid(
        "offer requires H.264 Constrained Baseline, packetization mode 1, level 3.1 or higher",
      )
    })?;
  let feedback = codec
    .rtcp_feedback
    .iter()
    .filter_map(|fb| {
      let (typ, parameter) = fb.trim().split_once(' ').unwrap_or((fb.trim(), ""));
      matches!(
        (typ, parameter),
        ("nack", "" | "pli") | ("ccm", "fir") | ("transport-cc", "")
      )
      .then(|| RTCPFeedback {
        typ: typ.into(),
        parameter: parameter.into(),
      })
    })
    .collect();
  let params = RTCRtpCodecParameters {
    capability: RTCRtpCodecCapability {
      mime_type: MIME_TYPE_H264.to_owned(),
      clock_rate: 90_000,
      channels: 0,
      sdp_fmtp_line: fmtp,
      rtcp_feedback: feedback,
    },
    payload_type: codec.payload_type,
    ..Default::default()
  };
  Ok((offer, params))
}

fn answer_fmtp(fmtp: &str) -> Option<String> {
  let field = |name: &str| {
    fmtp
      .split(';')
      .filter_map(|pair| pair.trim().split_once('='))
      .find_map(|(key, val)| key.trim().eq_ignore_ascii_case(name).then_some(val.trim()))
  };
  let [idc, constraints, level] = field("profile-level-id")
    .filter(|p| p.len() == 6)
    .and_then(|p| <[u8; 3]>::try_from(hex::decode(p).ok()?).ok())?;
  // RFC 6184 Table 5 gives three equivalent encodings of Constrained Baseline.
  let baseline = match idc {
    0x42 => constraints & 0x4f == 0x40,
    0x4d => constraints & 0x8f == 0x80,
    0x58 => constraints & 0xcf == 0xc0,
    _ => false,
  };
  if field("packetization-mode") != Some("1") || !baseline || level < 31 {
    return None;
  }
  let mut answer = format!("packetization-mode=1;profile-level-id={idc:02x}{constraints:02x}1f");
  if field("level-asymmetry-allowed") == Some("1") {
    answer.push_str(";level-asymmetry-allowed=1");
  }
  Some(answer)
}

#[cfg(test)]
mod tests {
  use super::answer_fmtp;

  #[test]
  fn h264_requires_a_compatible_profile_packetizer_and_decoder_level() {
    for profile in ["42e01f", "4D8020", "58c02a"] {
      assert!(
        answer_fmtp(&format!(
          "profile-level-id={profile};level-asymmetry-allowed=1;packetization-mode=1"
        ))
        .unwrap()
        .ends_with("1f;level-asymmetry-allowed=1")
      );
    }
    for profile in ["42001f", "64001f", "42e015", "42e01", "42e01f00"] {
      assert!(answer_fmtp(&format!("packetization-mode=1;profile-level-id={profile}")).is_none());
    }
    assert!(answer_fmtp("profile-level-id=42e01f;packetization-mode=0").is_none());
  }
}
