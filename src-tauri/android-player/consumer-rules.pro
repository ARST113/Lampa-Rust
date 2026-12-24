# Upstream release disables minification; the Lampa host enables R8.
# Keep JNI entry points or hard-coded FindClass names used by the pinned codecs.
-keep class io.github.peerless2012.ass.** { *; }
-keep class com.brouken.player.FfmpegVideoDecoder { *; }
-keep class com.brouken.player.Ac3Encoder { *; }
-keep class androidx.media3.decoder.ffmpeg.** { *; }
-keep class androidx.media3.decoder.av1.** { *; }
-keep class androidx.media3.decoder.iamf.** { *; }
-keep class androidx.media3.decoder.mpegh.** { *; }
