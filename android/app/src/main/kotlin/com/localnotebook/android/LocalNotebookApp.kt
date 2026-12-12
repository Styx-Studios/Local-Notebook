package com.localnotebook.android

import android.app.Application
import com.localnotebook.android.data.SettingsRepository
import com.localnotebook.android.data.VaultRepository

class LocalNotebookApp : Application() {
    lateinit var vaultRepo: VaultRepository
        private set
    lateinit var settingsRepo: SettingsRepository
        private set

    override fun onCreate() {
        super.onCreate()
        vaultRepo    = VaultRepository(applicationContext)
        settingsRepo = SettingsRepository(applicationContext)
    }
}
