package ru.siriusfrk.hvatit

import android.app.Activity
import android.graphics.Typeface
import android.net.Uri
import android.os.Bundle
import android.util.TypedValue
import android.view.View
import android.view.ViewGroup
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.Button
import android.widget.LinearLayout
import android.widget.TextView
import androidx.core.content.ContextCompat
import androidx.core.net.toUri
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat

/**
 * What Health Connect shows from its permission screen ("why does the app need this", Android ≤ 13: action
 * `androidx.health.ACTION_SHOW_PERMISSIONS_RATIONALE`; Android 14+: the `VIEW_PERMISSION_USAGE` alias): a short
 * explanation and the privacy policy (the same page as in the store listing).
 */
class HealthRationaleActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val pad = dp(20)
        val ink = ContextCompat.getColor(this, R.color.hz_ink)
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(ContextCompat.getColor(this@HealthRationaleActivity, R.color.hz_bg))
        }
        val title = TextView(this).apply {
            text = L10n.string(this@HealthRationaleActivity, R.string.health_rationale_title)
            setTextColor(ink)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 22f)
            typeface = Typeface.create(Typeface.SERIF, Typeface.BOLD)
            setPadding(pad, pad, pad, dp(8))
        }
        val body = TextView(this).apply {
            text = L10n.string(this@HealthRationaleActivity, R.string.health_rationale_body)
            setTextColor(ink)
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            setLineSpacing(0f, 1.2f)
            setPadding(pad, 0, pad, dp(12))
        }
        val offline = TextView(this).apply {
            text = L10n.localized(this@HealthRationaleActivity).getString(R.string.health_rationale_offline, PRIVACY_URL)
            setTextColor(ink)
            setPadding(pad, dp(12), pad, dp(12))
            visibility = View.GONE
        }
        val openInBrowser = Button(this).apply {
            text = L10n.string(this@HealthRationaleActivity, R.string.health_rationale_open_browser)
            setOnClickListener { openExternally(PRIVACY_URL.toUri()) }
        }
        val web = WebView(this).apply {
            settings.javaScriptEnabled = false
            settings.allowFileAccess = false
            setBackgroundColor(ContextCompat.getColor(this@HealthRationaleActivity, R.color.hz_bg))
            webViewClient = object : WebViewClient() {
                override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                    // The policy stays here; any other link opens in the browser.
                    if (request.url.host == Links.HOST) return false
                    openExternally(request.url)
                    return true
                }

                override fun onReceivedError(view: WebView, request: WebResourceRequest, error: WebResourceError) {
                    if (request.isForMainFrame) {
                        view.visibility = View.GONE
                        offline.visibility = View.VISIBLE
                    }
                }
            }
            loadUrl(PRIVACY_URL)
        }
        root.addView(title)
        root.addView(body)
        root.addView(openInBrowser, LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
            marginStart = pad
            bottomMargin = dp(8)
        })
        root.addView(offline)
        root.addView(web, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1f))
        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsetsCompat.CONSUMED
        }
        setContentView(root)
        SystemBars.applyAppearance(this)
    }

    private fun openExternally(uri: Uri) {
        if (!AppBridge.openInCustomTab(this, uri)) AppBridge.openExternal(this, uri)
    }

    private fun dp(v: Int): Int = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v.toFloat(), resources.displayMetrics).toInt()

    companion object {
        const val PRIVACY_URL = "https://${Links.HOST}/privacy"
    }
}
