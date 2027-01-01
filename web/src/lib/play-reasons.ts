/** The reasons the server gives for repackaging or converting, in words. */
export const PLAY_REASONS: Record<string, string> = {
  container_not_supported: 'this browser does not open the file type',
  video_codec_not_supported: 'this browser cannot decode the picture',
  video_bit_depth_not_supported: 'this browser cannot show 10-bit pictures',
  hdr_not_supported: 'this screen does not show HDR',
  video_resolution_not_supported: 'the picture is larger than this browser plays',
  audio_codec_not_supported: 'this browser cannot play the sound',
  audio_channels_not_supported: 'this browser cannot play that many sound channels',
  audio_track_chosen: 'this browser plays only the first sound track of the file',
  bitrate_over_limit: 'the file is above the limit for this connection',
  quality_chosen: 'a lower quality was chosen',
  subtitle_burn_in: 'the subtitles are drawn into the picture',
  previous_failed: 'another way of playing did not work here',
  stalled: 'it kept stopping here',
  line_slow: 'the connection is too slow for a larger picture',
  larger_again: 'it played well for a while, so the picture became larger again',
  failed_before: 'this way worked here the last time, and another one did not',
  keyframes_not_read: 'the file is not read yet',
  server_slow: 'the server is too slow for a larger picture of this movie',
  server_busy: 'the server is busy, so a lighter picture is made',
}

export function reasonWords(reasons: string[]): string {
  return reasons.map((r) => PLAY_REASONS[r] ?? r).join('; ')
}
