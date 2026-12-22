package io.github.vafu.mist.android

import android.Manifest
import android.content.Intent
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import io.github.vafu.mist.MistApp
import io.github.vafu.mist.kmp.android.AndroidContent
import io.github.vafu.mist.kmp.ext.notifications.android.AndroidNotificationAccess
import kotlinx.coroutines.launch

public class MainActivity : ComponentActivity() {
    private var notificationPostingGranted: Boolean by mutableStateOf(false)
    private var notificationListenerGranted: Boolean by mutableStateOf(false)
    private var pairOffer: String? by mutableStateOf(null)

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        pairOffer = intent.getStringExtra(EXTRA_PAIR_OFFER)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        pairOffer = intent.getStringExtra(EXTRA_PAIR_OFFER)
        updateNotificationPermissions()
        setContent {
            val controller = remember { AndroidMistController(this) }
            val serviceState by controller.state.collectAsState()
            DisposableEffect(controller) {
                onDispose(controller::close)
            }
            val offer = pairOffer
            LaunchedEffect(offer, serviceState.ready) {
                if (offer != null && serviceState.ready) {
                    runCatching { controller.acceptPairing(offer) }
                        .onSuccess { pairOffer = null }
                        .onFailure { android.util.Log.e("MistMain", "Pairing failed", it) }
                }
            }
            val notificationPermission = rememberLauncherForActivityResult(
                ActivityResultContracts.RequestPermission(),
            ) { updateNotificationPermissions() }
            val scope = rememberCoroutineScope()
            val shareFilePicker = rememberLauncherForActivityResult(
                ActivityResultContracts.OpenDocument(),
            ) { uri ->
                if (uri != null) {
                    scope.launch {
                        val path = controller.cacheSharedFile(
                            uri,
                            AndroidContent.displayName(this@MainActivity, uri),
                        )
                        if (path != null) {
                            runCatching { controller.shareFile(path) }
                        }
                    }
                }
            }

            MaterialTheme {
                Surface {
                    when {
                        serviceState.startupError != null -> Text(serviceState.startupError.orEmpty())
                        !serviceState.ready -> CircularProgressIndicator()
                        else -> MistApp(
                            controller = controller,
                            notificationPostingGranted = notificationPostingGranted,
                            notificationListenerGranted = notificationListenerGranted,
                            requestNotificationPosting = {
                                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                    notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
                                }
                            },
                            requestNotificationListener = {
                                startActivity(AndroidNotificationAccess.listenerSettingsIntent())
                            },
                            pickAndShareFile = { shareFilePicker.launch(arrayOf("*/*")) },
                        )
                    }
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        updateNotificationPermissions()
    }

    private fun updateNotificationPermissions() {
        notificationPostingGranted = AndroidNotificationAccess.isPostingGranted(this)
        notificationListenerGranted = AndroidNotificationAccess.isListenerGranted(
            this,
            MistNotificationListenerService::class.java,
        )
    }

    private companion object {
        const val EXTRA_PAIR_OFFER = "io.github.vafu.mist.PAIR_OFFER"
    }
}
