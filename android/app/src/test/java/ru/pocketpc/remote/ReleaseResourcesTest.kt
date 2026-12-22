package ru.pocketpc.remote

import android.content.pm.ApplicationInfo
import android.graphics.drawable.AdaptiveIconDrawable
import android.os.Build
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.xmlpull.v1.XmlPullParser

@RunWith(RobolectricTestRunner::class)
@Config(sdk=[29,35])
class ReleaseResourcesTest {
    @Test fun noAppDataIsEligibleForCloudBackupOrDeviceTransfer(){
        val app=RuntimeEnvironment.getApplication()
        assertEquals(0,app.applicationInfo.flags and ApplicationInfo.FLAG_ALLOW_BACKUP)
        val expected=setOf("root","file","database","sharedpref","external","device_root","device_file","device_database","device_sharedpref")
        val scopes=mutableMapOf<String,MutableSet<String>>();var mode=""
        app.resources.getXml(R.xml.data_extraction_rules).use{xml->
            while(xml.next()!=XmlPullParser.END_DOCUMENT){
                if(xml.eventType!=XmlPullParser.START_TAG)continue
                when(xml.name){
                    "cloud-backup","device-transfer"->{mode=xml.name;scopes[mode]=mutableSetOf()}
                    "include"->fail("No data should be included")
                    "exclude"->{assertEquals(".",xml.getAttributeValue(null,"path"));scopes.getValue(mode).add(xml.getAttributeValue(null,"domain"))}
                }
            }
        }
        assertEquals(setOf("cloud-backup","device-transfer"),scopes.keys);scopes.values.forEach{assertEquals(expected,it)}
    }
    @Test fun normalAndThemedLauncherLayersAndFormattedCopy(){
        val app=RuntimeEnvironment.getApplication()
        val icon=app.getDrawable(R.mipmap.ic_signal) as AdaptiveIconDrawable
        assertNotNull(icon.background);assertNotNull(icon.foreground)
        if(Build.VERSION.SDK_INT>=33)assertNotNull(icon.monochrome)
        assertEquals("42%",app.getString(R.string.volume_percent,42))
        assertEquals("Установить обновление 1.2.3",app.getString(R.string.install_version,"1.2.3"))
    }
}
