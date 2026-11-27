package com.lampa.desktop

import android.os.Bundle
import androidx.activity.enableEdgeToEdge
import org.lampa.player.NativePlayer

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    enableEdgeToEdge()
    super.onCreate(savedInstanceState)
  }

  override fun onResume() {
    super.onResume()
    NativePlayer.handshake(this)
  }
}
