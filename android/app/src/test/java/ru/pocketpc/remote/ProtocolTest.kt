package ru.pocketpc.remote

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.net.URL
import java.net.Proxy
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.security.cert.Certificate
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.security.MessageDigest
import javax.net.ssl.HttpsURLConnection
import java.util.Base64

class ProtocolTest {
    private fun code(url:String,sha:String="a".repeat(64),token:String="b".repeat(64))="pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(JSONObject().put("url",url).put("sha256",sha).put("token",token).toString().toByteArray())
    private val good="https://192.168.58.12:47823"
    @Test fun acceptsLocalExplicitAddresses(){for(h in listOf("10.0.0.1","172.16.0.1","172.31.0.244","192.168.58.12")) assertEquals(h,Pairing.parse(code("https://"+h+":47823")).host)}
    @Test fun rejectsUnsafeOriginsAndInvalidCredentials(){
        for(x in listOf("http://192.168.1.1:47823","https://8.8.8.8:47823","https://127.0.0.1:47823","https://192.168.1.1.nip.io:47823","https://172.32.0.1:47823","https://u@192.168.1.1:47823",good+"/",good+"?k=secret",good+"#x","https://192.168.1.258:33","https://192.168.001.001:33","https://192.168.1.1:0","https://192.168.1.1:65536")){
            assertTrue(x,runCatching{Pairing.parse(code(x))}.isFailure)
        }
        assertTrue(runCatching{Pairing.parse(code(good,token="abc"))}.isFailure)
        assertTrue(runCatching{Pairing.parse("pcr1:bad%")}.isFailure)
        assertFalse(Pairing.parse(code(good)).toString().contains("b".repeat(64)))
    }
    private fun cert():X509Certificate=javaClass.getResourceAsStream("/local-test.cer").use{CertificateFactory.getInstance("X.509").generateCertificate(it) as X509Certificate}
    @Test fun requiresExactPinnedLeafAndExactIpSan(){
        val cert=cert();val hex=MessageDigest.getInstance("SHA-256").digest(cert.encoded).joinToString(""){"%02x".format(it)}
        PinTrust(Pairing.parse(code(good,hex))).checkServerTrusted(arrayOf(cert),"RSA")
        assertTrue(runCatching{PinTrust(Pairing.parse(code(good))).checkServerTrusted(arrayOf(cert),"RSA")}.isFailure)
        assertTrue(runCatching{PinTrust(Pairing.parse(code("https://192.168.58.13:47823",hex))).checkServerTrusted(arrayOf(cert),"RSA")}.isFailure)
    }
    private class Fake(u:URL,val result:Int,val resp:String):HttpsURLConnection(u){
        val posted=ByteArrayOutputStream()
        override fun getResponseCode()=result;override fun getErrorStream()=ByteArrayInputStream(resp.toByteArray());override fun getInputStream()=ByteArrayInputStream(resp.toByteArray())
        override fun getOutputStream()=posted;override fun connect(){};override fun disconnect(){};override fun usingProxy()=false
        override fun getCipherSuite()="TLS";override fun getLocalCertificates():Array<Certificate>?=null
        override fun getServerCertificates():Array<Certificate> = emptyArray()
    }
    @Test fun unconfirmedCommandIsNotReplayedAndUnknownReasonsAreNotDisplayed(){
        for(reason in listOf("action_unconfirmed","control_busy","network_changed","network_unavailable","other")){
            var calls=0
            val remote=RemoteApi(Pairing.parse(code(good))){u->calls++;Fake(u,503,JSONObject().put("error",reason).toString())}
            val error=assertThrows(HttpFailure::class.java){remote.confirm("lock","a".repeat(48))}
            assertEquals(1,calls);assertEquals(503,error.status);assertEquals(reason.takeUnless{it=="other"},error.reason)
        }
    }
    @Test fun noRedirectAndNoAuthInUrl(){
        var single:Fake?=null;var count=0
        val api=RemoteApi(Pairing.parse(code(good))){u->count++;Fake(u,302,"{}").also{single=it}}
        val e=runCatching{api.status()}.exceptionOrNull() as HttpFailure
        assertEquals(302,e.status);assertEquals(1,count);assertFalse(single!!.instanceFollowRedirects)
        assertEquals(good+"/api/status",single!!.url.toString());assertEquals("Bearer "+"b".repeat(64),single!!.getRequestProperty("Authorization"))
    }
    @Test fun downloadUsesLimitsOfTheNetworkThatOpensTheConnection(){
        // Default may be VPN/mobile, while the paired HTTPS socket is bound to home Wi-Fi.
        val expected=UpdateInfo("1.2.4",7,"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",3)
        for((defaultFree,wifiFree) in listOf(true to false,false to true,true to null)){
            val costs=mapOf("default" to defaultFree,"pairedWifi" to wifiFree)
            val checked=mutableListOf<String>();val opened=mutableListOf<String>()
            val api=RemoteApi(Pairing.parse(code(good)),BoundRoute{url,consent->
                onSelectedLan({"pairedWifi"},{net->checked+=net;costs[net]},consent){net->opened+=net;Fake(url,200,"abc")}
            })
            val dest=java.io.File.createTempFile("bound-wifi-fixture",".apk")
            try{
                if(wifiFree==true){api.downloadUpdate(expected,dest);assertEquals("abc",dest.readText())}
                else {assertThrows(GlobalRelease.MeteredDownloadDeferred::class.java){api.downloadUpdate(expected,dest)};assertTrue(opened.isEmpty());api.downloadUpdate(expected,dest,true)}
                assertEquals(listOf("pairedWifi"),opened);assertTrue(checked.isNotEmpty());assertTrue(checked.all{it=="pairedWifi"})
            }finally{dest.delete()}
        }
    }
    @Test fun updateUsesFixedAuthenticatedPathsAndVerifiesEveryByte(){
        val endpoints=mutableListOf<Fake>();val digest="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        val api=RemoteApi(Pairing.parse(code(good))){u->
            val content=if(u.path=="/api/update/android")JSONObject().put("ok",true).put("version","1.2.1").put("version_code",4).put("sha256",digest).put("size",3L).toString() else "abc"
            Fake(u,200,content).also{endpoints+=it}
        }
        val info=api.updateInfo(); val dest=java.io.File.createTempFile("verified-release-",".apk")
        try{api.downloadUpdate(info,dest);assertEquals("abc",dest.readText());assertEquals(listOf("/api/update/android","/api/update/android/apk"),endpoints.map{it.url.path});for(e in endpoints){assertFalse(e.instanceFollowRedirects);assertEquals("Bearer "+"b".repeat(64),e.getRequestProperty("Authorization"))}}finally{dest.delete()}
    }
    @Test fun postsOnlyExplicitSafeOperation(){
        val calls=mutableListOf<Fake>();val api=RemoteApi(Pairing.parse(code(good))){u-> Fake(u,200,JSONObject().put("ok",true).put("challenge","c".repeat(48)).toString()).also{calls+=it} }
        assertTrue(runCatching{api.prepare("unsupported")}.isFailure);assertTrue(calls.isEmpty())
        val challenge=api.prepare("lock");assertEquals(1,calls.size);assertEquals("/api/action/prepare",calls[0].url.path)
        api.confirm("lock",challenge);assertEquals(2,calls.size);assertEquals("/api/action/confirm",calls[1].url.path)
        api.volume(73);val posted=JSONObject(calls.last().posted.toString("UTF-8"));assertEquals(73,posted.getInt("percent"));assertEquals(1,posted.length())
    }

    @Test fun v127FixedActionsAndMinuteBoundChallenges() {
        val calls=mutableListOf<Fake>()
        val remote=RemoteApi(Pairing.parse(code(good))){u->Fake(u,200,JSONObject().put("ok",true).put("challenge","c".repeat(48)).toString()).also{calls+=it}}
        for(action in listOf("sleep","restart","shutdown")){
            val ch=remote.prepare(action)
            assertFalse(JSONObject(calls.last().posted.toString("UTF-8")).has("delay_seconds"))
            remote.confirm(action,ch)
            for(seconds in listOf(60,1800,86400)){
                val ticket=remote.prepare(action,seconds)
                val prep=JSONObject(calls.last().posted.toString("UTF-8"))
                assertEquals(action,prep.getString("action"));assertEquals(seconds,prep.getInt("delay_seconds"))
                remote.confirm(action,ticket,seconds)
                val conf=JSONObject(calls.last().posted.toString("UTF-8"))
                assertEquals(ticket,conf.getString("challenge"));assertEquals(seconds,conf.getInt("delay_seconds"))
            }
        }
        val count=calls.size
        for(invalid in listOf(-60,0,1,61,86460,Int.MAX_VALUE))assertThrows(IllegalArgumentException::class.java){remote.prepare("sleep",invalid)}
        assertThrows(IllegalArgumentException::class.java){remote.prepare("lock",60)}
        assertThrows(IllegalArgumentException::class.java){remote.media("unsupported")}
        assertEquals(count,calls.size)
        for(action in listOf("previous","play_pause","next")){
            remote.media(action);val req=calls.last();assertEquals("/api/media",req.url.path)
            assertEquals(action,JSONObject(req.posted.toString("UTF-8")).getString("action"))
        }
        remote.cancelTimer();assertEquals("/api/timer/cancel",calls.last().url.path)
        assertEquals(0,JSONObject(calls.last().posted.toString("UTF-8")).length())
    }
    @Test fun v127TimerConflictsHaveScopedReasonsAndNeverRetry(){
        for(reason in listOf("timer_active","timer_not_active","untrusted")){
            var calls=0
            val remote=RemoteApi(Pairing.parse(code(good))){u->calls++;Fake(u,409,JSONObject().put("error",reason).toString())}
            val err=assertThrows(HttpFailure::class.java){remote.cancelTimer()}
            assertEquals(1,calls);assertEquals(409,err.status);assertEquals(reason.takeUnless{it=="untrusted"},err.reason)
        }
    }
    @Test fun v127CapabilitiesAndTelemetryAreTypedAndOptional() {
        assertFalse(ControlStatus.supports(JSONObject(),"media"))
        assertFalse(ControlStatus.supports(JSONObject("""{"capabilities":{"media":"true"}}"""),"media"))
        assertTrue(ControlStatus.supports(JSONObject("""{"capabilities":{"media":true}}"""),"media"))
        val status=JSONObject("""{"cpu_fan_rpm":0,"gpu_fan_rpm":1550,"power_timer":{"action":"shutdown","remaining_seconds":1782}}""")
        assertEquals(1782,ControlStatus.timer(status)?.seconds)
        for(value in listOf<Any>(0,100000,"100",123.5,-1,100001,JSONObject.NULL)){
            status.put("cpu_fan_rpm",value).put("gpu_fan_rpm",value)
            assertEquals(1782,ControlStatus.timer(status)?.seconds)
        }
        status.remove("cpu_fan_rpm");status.remove("gpu_fan_rpm")
        assertEquals(1782,ControlStatus.timer(status)?.seconds)
        status.put("power_timer",JSONObject("""{"action":"lock","remaining_seconds":3}"""));assertNull(ControlStatus.timer(status))
        assertEquals("29:42",ControlStatus.clock(1782));assertEquals("24:00:00",ControlStatus.clock(86400))
    }
    @Test fun v129BoundedTypedStatusAndUnicodeNames() {
        val id="a".repeat(32);fun entry(key:String=id,name:Any="Игровая библиотека",icon:Any="game")=JSONObject().put("id",key).put("name",name).put("icon",icon)
        fun status(list:List<Any>,cap:Any=true)=JSONObject().put("capabilities",JSONObject().put("quick_launch",cap)).put("apps",org.json.JSONArray(list))
        val unicode="🎮".repeat(40)
        val valid=entry(name=unicode).put("url","https://example.invalid/ignored")
        assertTrue(QuickApps.from(status(listOf(valid),"true")).isEmpty())
        assertEquals(listOf(QuickApp(id,unicode,"game")),QuickApps.from(status(listOf(valid,entry()))))
        for(bad in listOf(entry("A".repeat(32)),entry("../browser"),entry(name=unicode+"a"),entry(name=" \t"),entry(name="App\nFake"),entry(name="App\u202Etxt"),entry(name="A\uD800"),entry(name=42),entry(icon="file://bad"),entry(icon=3),JSONObject.NULL)){
            assertTrue("malformed entry",QuickApps.from(status(listOf(bad))).isEmpty())
        }
        val many=(1..30).map{entry(it.toString(16).padStart(32,'0'))}
        assertEquals(12,QuickApps.from(status(many)).size)
        assertFalse(QuickApps.fresh(100,99));assertTrue(QuickApps.fresh(100,12099));assertFalse(QuickApps.fresh(100,12100))
    }
    @Test fun v129OnlyTwoPinnedRoutesAndNoRetriesForUnconfirmedQuickAction() {
        val calls=mutableListOf<Fake>();val id="f".repeat(32)
        var code=200;var response="""{"ok":true}"""
        val api=RemoteApi(Pairing.parse(code(good))){url->Fake(url,code,response).also{calls+=it}}
        api.displayOff();api.launchApp(id)
        assertEquals(listOf("/api/display/off","/api/launch"),calls.map{it.url.path})
        assertEquals("{}",calls[0].posted.toString("UTF-8"))
        assertEquals(setOf("id"),JSONObject(calls[1].posted.toString("UTF-8")).keys().asSequence().toSet())
        assertEquals(id,JSONObject(calls[1].posted.toString("UTF-8")).getString("id"))
        for(c in calls){assertEquals("POST",c.requestMethod);assertFalse(c.instanceFollowRedirects);assertEquals("Bearer "+"b".repeat(64),c.getRequestProperty("Authorization"))}
        for(bad in listOf("https://example.invalid/app","..","A".repeat(32),"a".repeat(33)))assertThrows(IllegalArgumentException::class.java){api.launchApp(bad)}
        assertEquals(2,calls.size)
        response="""{"ok":"true"}""";assertThrows(HttpFailure::class.java){api.displayOff()};assertEquals(3,calls.size)
        for(bad in listOf("""{"ok":false}""","{}","not JSON")){
            response=bad;assertEquals("action_unconfirmed",assertThrows(HttpFailure::class.java){api.displayOff()}.reason)
        }
        code=503;response="""{"error":"action_unconfirmed"}"""
        assertEquals("action_unconfirmed",assertThrows(HttpFailure::class.java){api.launchApp(id)}.reason);assertEquals(7,calls.size)
    }
    @Test fun v130NetworkRatesAreStrictOptionalAndBounded(){
        val obj=JSONObject("""{"network":{"kind":"ethernet","download_bps":125000000,"upload_bps":8400000}}""")
        assertEquals(NetworkReading("ethernet",125000000,8400000),NetworkReading.from(obj))
        val data=obj.getJSONObject("network")
        data.put("kind","wifi").put("download_bps",0).put("upload_bps",1_000_000_000_000L)
        assertEquals(NetworkReading("wifi",0,1_000_000_000_000L),NetworkReading.from(obj))
        for(bad in listOf<Any>(-1,1_000_000_000_001L,1.2,0.0,"42",true,JSONObject.NULL,java.math.BigInteger("100000000000000000000000000000000"))){
            data.put("download_bps",bad);assertNull(NetworkReading.from(obj))
        }
        data.put("download_bps",3)
        for(bad in listOf<Any>("unknown","ETHERNET",3,true,JSONObject.NULL)){
            data.put("kind",bad);assertNull(NetworkReading.from(obj))
        }
        data.put("kind","wifi");data.remove("upload_bps");assertNull(NetworkReading.from(obj))
        obj.put("network",JSONObject.NULL);assertNull(NetworkReading.from(obj))
        obj.remove("network");assertNull(NetworkReading.from(obj));assertNull(NetworkReading.from(null))
    }
    @Test fun v130DecimalBitRateFormattingMatchesBothPlatforms(){
        val pairs=mapOf(0L to "0 бит/с", 1L to "1 бит/с",999L to "999 бит/с",1000L to "1 Кбит/с",
            1001L to "1 Кбит/с",1450L to "1,5 Кбит/с",1_000_000L to "1 Мбит/с",
            8_400_000L to "8,4 Мбит/с",125_000_000L to "125 Мбит/с",1_000_000_000L to "1 Гбит/с",
            1_000_000_000_000L to "1000 Гбит/с")
        for((raw,expected)in pairs)assertEquals(raw.toString(),expected,RateLabel.format(raw).text)
        assertThrows(IllegalArgumentException::class.java){RateLabel.format(-1)}
        assertThrows(IllegalArgumentException::class.java){RateLabel.format(Long.MAX_VALUE)}
    }
    @Test fun optionalLoopbackDryRunBackend(){
        val exe=System.getenv("POCKET_DRYRUN_EXE");assumeTrue(!exe.isNullOrBlank())
        val proc=ProcessBuilder(exe!!,"--integration-dry-run").start()
        try {
            val reader=proc.inputStream.bufferedReader()
            val until=System.nanoTime()+java.util.concurrent.TimeUnit.SECONDS.toNanos(12)
            while(!reader.ready() && proc.isAlive && System.nanoTime()<until)Thread.sleep(40)
            assertTrue("No dry-run handshake",reader.ready())
            val p=Pairing.parse(reader.readLine())
            // 1.1 fixture listens on loopback only. Cert has both the real private address
            // and 127.0.0.1 in its IP SAN; neither production checks nor JSSE host verification are disabled.
            val loop=System.getenv("POCKET_DRYRUN_LOOPBACK")=="1"
            val open:(URL)->HttpsURLConnection={u->
                val destination=if(loop)URL("https","127.0.0.1",u.port,u.file) else u
                destination.openConnection(Proxy.NO_PROXY) as HttpsURLConnection
            }
            val api=RemoteApi(p,open)
            val j=api.status()
            assertTrue(j.getBoolean("ok"));assertTrue(j.getString("pc_name").isNotBlank());assertTrue(j.has("cpu_percent"));assertTrue(j.has("gpu_percent"))
            if(j.optString("server_version").let{it.startsWith("1.1")||it.startsWith("1.2")}){
                assertTrue(j.has("wake_mac"));assertTrue(j.has("wake_broadcast"))
                if(!j.isNull("wake_mac")){
                    assertNotNull(Wake.macOrNull(j.getString("wake_mac")))
                    assertTrue(Pairing.isPrivateIPv4(j.getString("wake_broadcast")))
                    assertTrue("Authenticated MAC does not match local invite",Wake.macOrNull(j.getString("wake_mac"))==p.wakeMac)
                    assertTrue("Authenticated subnet does not match local invite",j.getString("wake_broadcast")==p.wakeBroadcast)
                }
            }
            // Exercise the new contract strictly in the launched loopback-only dry-run fixture.
            // Never send controls to a real paired computer, even if an old fixture reports capabilities.
            val expectedVersion=System.getenv("POCKET_DRYRUN_EXPECT_VERSION") ?: if(System.getenv("POCKET_DRYRUN_REQUIRE_127")=="1") "1.2.7" else null
            if(expectedVersion!=null){
                assertTrue("Use the loopback-only dry run",loop);assertEquals("PC Buddy QA",j.getString("pc_name"))
                assertEquals(expectedVersion,j.getString("server_version"))
                if(expectedVersion in setOf("1.2.8","1.2.9","1.3.0","1.3.1")) {
                    assertFalse("CPU fan must be absent",j.has("cpu_fan_rpm"))
                    assertFalse("GPU fan must be absent",j.has("gpu_fan_rpm"))
                    assertTrue("CPU temperature key remains",j.has("cpu_temp_c"))
                    assertTrue("GPU temperature key remains",j.has("gpu_temp_c"))
                    val track=NowPlaying.from(j)?:error("Missing dry-run media session")
                    assertEquals("Night Drive",track.title);assertEquals("Neon Waves",track.artist);assertEquals("playing",track.state)
                    val digest=requireNotNull(track.artworkId)
                    assertTrue("Digest-verified fixture artwork",api.artwork(digest)?.isNotEmpty()==true)
                    val unauth=RemoteApi(Pairing.parse(code(p.origin,sha=p.pin,token=if(p.token=="0".repeat(64))"1".repeat(64) else "0".repeat(64))),open)
                    assertEquals(401,assertThrows(HttpFailure::class.java){unauth.artwork(digest)}.status)
                }
                if(expectedVersion in setOf("1.2.9","1.3.0","1.3.1")){
                    assertTrue(ControlStatus.supports(j,"display_off"));assertTrue(ControlStatus.supports(j,"quick_launch"))
                    val id=QuickApps.from(j).first().id
                    val unauth=RemoteApi(Pairing.parse(code(p.origin,sha=p.pin,token=if(p.token=="0".repeat(64))"1".repeat(64) else "0".repeat(64))),open)
                    assertEquals(401,assertThrows(HttpFailure::class.java){unauth.displayOff()}.status)
                    assertEquals(401,assertThrows(HttpFailure::class.java){unauth.launchApp(id)}.status)
                    // Send invalid test bodies directly through pinned TLS, not through the validated production builder.
                    fun reject(path:String,json:String):Int{
                        val conn=open(URL(p.origin+path));try{
                            conn.sslSocketFactory=javax.net.ssl.SSLContext.getInstance("TLS").apply{init(null,arrayOf<javax.net.ssl.TrustManager>(PinTrust(p)),null)}.socketFactory
                            conn.instanceFollowRedirects=false;conn.connectTimeout=3200;conn.readTimeout=4200;conn.requestMethod="POST"
                            conn.setRequestProperty("Content-Type","application/json");conn.setRequestProperty("Authorization","Bearer "+p.token)
                            val data=json.toByteArray(Charsets.UTF_8);conn.doOutput=true;conn.setFixedLengthStreamingMode(data.size)
                            conn.outputStream.use{it.write(data)};return conn.responseCode
                        }finally{conn.disconnect()}
                    }
                    assertEquals(400,reject("/api/display/off","""{"unexpected":true}"""))
                    assertEquals(400,reject("/api/launch","""{"id":"invalid"}"""))
                    assertEquals(400,reject("/api/launch",JSONObject().put("id",id).put("extra",1).toString()))
                    assertTrue(api.displayOff().getBoolean("ok"));assertTrue(api.launchApp(id).getBoolean("ok"))
                }
                if(expectedVersion in setOf("1.3.0","1.3.1"))assertEquals(NetworkReading("ethernet",125_000_000,8_400_000),NetworkReading.from(j))
                for(cap in listOf("media","sleep","restart","power_timer"))assertTrue(cap,ControlStatus.supports(j,cap))
            }
            if(loop && j.optString("pc_name")=="PC Buddy QA" && ControlStatus.supports(j,"power_timer")){
                for(key in listOf("previous","play_pause","next"))assertTrue(api.media(key).getBoolean("ok"))
                val ticket=api.prepare("sleep",60)
                assertTrue(api.confirm("sleep",ticket,60).getBoolean("ok"))
                val t=ControlStatus.timer(api.status());assertEquals("sleep",t?.action);assertTrue(t?.seconds in 1..60)
                assertTrue(api.cancelTimer().getBoolean("ok"));assertTrue(api.status().isNull("power_timer"))
            }
            if(expectedVersion=="1.3.1") {
                assertNotNull("1.3.1 QR must contain the stable public key pin",p.spkiSha256)
                val badPin=if(p.spkiSha256=="0".repeat(64))"1".repeat(64) else "0".repeat(64)
                val wrongKey=JSONObject().put("url",p.origin).put("sha256",p.pin).put("spki_sha256",badPin).put("token",p.token)
                val wrongInvite="pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(wrongKey.toString().toByteArray())
                val wrongSpki=RemoteApi(Pairing.parse(wrongInvite),open)
                assertTrue("Wrong SPKI must fail TLS even when DER matches",runCatching{wrongSpki.status()}.exceptionOrNull() is javax.net.ssl.SSLException)
            }
            val wrong=Pairing.parse(code(p.origin,sha="a".repeat(64),token=p.token))
            val invalid=RemoteApi(wrong,open)
            assertTrue("Wrong pin must fail TLS",runCatching{invalid.status()}.exceptionOrNull() is javax.net.ssl.SSLException)
        }finally{proc.destroy();if(!proc.waitFor(2,java.util.concurrent.TimeUnit.SECONDS)){proc.destroyForcibly();proc.waitFor(2,java.util.concurrent.TimeUnit.SECONDS)}}
    }
}
