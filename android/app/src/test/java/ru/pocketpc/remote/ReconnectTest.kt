package ru.pocketpc.remote

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.net.InetAddress
import java.security.MessageDigest
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.util.Base64
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

class ReconnectTest {
    private val host="192.168.58.12"
    private val next="192.168.58.13"
    private val token="00112233445566778899aabbccddeeff".repeat(2)
    private val nonce="0123456789abcdef".repeat(2)
    private val timestamp=1712345678L
    private fun hex(bytes:ByteArray)=bytes.joinToString(""){"%02x".format(it)}
    private fun digest(bytes:ByteArray)=hex(MessageDigest.getInstance("SHA-256").digest(bytes))
    private fun qr(spki:Any?=null, pin:String="a".repeat(64),origin:String="https://$host:47823"):String {
        val j=JSONObject().put("url",origin).put("sha256",pin).put("token",token)
        if(spki!=null)j.put("spki_sha256",spki)
        return "pcr1:"+Base64.getUrlEncoder().withoutPadding().encodeToString(j.toString().toByteArray())
    }
    private fun decode(p:Pairing)=JSONObject(String(Base64.getUrlDecoder().decode(p.invitation().substring(5))))
    private fun cert()=javaClass.getResourceAsStream("/local-test.cer").use{CertificateFactory.getInstance("X.509").generateCertificate(it) as X509Certificate}
    @Test fun v2RoundTripRetainsStablePinThroughWakeEdit() {
        val p=Pairing.parse(qr("b".repeat(64)))
        assertEquals("b".repeat(64),decode(p).getString("spki_sha256"))
        assertEquals("b".repeat(64),decode(p.withWake("00:11:22:33:44:55","192.168.58.255",true)).getString("spki_sha256"))
        assertFalse(decode(Pairing.parse(qr())).has("spki_sha256"))
        for(bad in listOf(JSONObject.NULL,42,"","B".repeat(64),"b".repeat(63))) {
            assertThrows(IllegalArgumentException::class.java){Pairing.parse(qr(bad))}
        }
    }
    @Test fun v2TrustUsesStableSpkiButStillRequiresExactIpSan() {
        val c=cert()
        val keyPin=digest(c.publicKey.encoded)
        val derPin=digest(c.encoded)
        // Different DER pin simulates a leaf renewal using the previously paired key.
        PinTrust(Pairing.parse(qr(keyPin))).checkServerTrusted(arrayOf(c),"RSA")
        assertThrows(java.security.cert.CertificateException::class.java){
            PinTrust(Pairing.parse(qr("b".repeat(64),derPin))).checkServerTrusted(arrayOf(c),"RSA")
        }
        assertThrows(java.security.cert.CertificateException::class.java){
            PinTrust(Pairing.parse(qr(keyPin,derPin,"https://$next:47823"))).checkServerTrusted(arrayOf(c),"RSA")
        }
        assertThrows(java.security.cert.CertificateException::class.java){
            PinTrust(Pairing.parse(qr())).checkServerTrusted(arrayOf(c),"RSA")
        }
    }

    private val canonical="PCB1|192.168.58.13|47823|1712345678|0123456789abcdef0123456789abcdef"
    private val mac="96873854f4abbeee980cc1c9d820ddd052384d0763c5325bd2162785038d51fb"
    @Test fun v2BeaconMatchesWindowsFixtureAndRejectsLegacyReplayAndTampering() {
        val p=Pairing.parse(qr("c".repeat(64)))
        val packet="$canonical|$mac".toByteArray(Charsets.US_ASCII)
        assertEquals(next,ReconnectBeacon.candidate(packet,packet.size,next,p,timestamp))
        assertNull(ReconnectBeacon.candidate(packet,packet.size,host,p,timestamp))
        assertNull(ReconnectBeacon.candidate(packet,packet.size,next,p,timestamp+61))
        assertNull(ReconnectBeacon.candidate(packet,packet.size,next,p,timestamp-61))
        assertNull(ReconnectBeacon.candidate(packet,packet.size,next,Pairing.parse(qr()),timestamp))
        for(text in listOf("$canonical|"+mac.uppercase(),
            "$canonical|$mac\n",canonical.replace("47823","47822")+"|$mac",
            canonical.replace(next,"192.168.058.13")+"|$mac",
            "$canonical|"+mac.dropLast(1)+"a", "$canonical|$mac|x")) {
            val b=text.toByteArray(Charsets.US_ASCII)
            assertNull(text,ReconnectBeacon.candidate(b,b.size,next,p,timestamp))
        }
        val over=ByteArray(161){'A'.code.toByte()}
        assertNull(ReconnectBeacon.candidate(over,over.size,next,p,timestamp))
        val bad=packet.clone().apply{this[0]=0xff.toByte()}
        assertNull(ReconnectBeacon.candidate(bad,bad.size,next,p,timestamp))
    }
    @Test fun relocationPreservesPeerCredentialsAndWakeWithoutAllowingLegacyMove() {
        val pair=Pairing.parse(qr("c".repeat(64))).withWake("00:11:22:33:44:55","192.168.58.255",true)
        val moved=pair.relocated(next)
        assertEquals(next,moved.host)
        assertEquals("https://$next:47823",moved.origin)
        assertEquals(token,moved.token);assertEquals(pair.pin,moved.pin)
        assertEquals("c".repeat(64),decode(moved).getString("spki_sha256"))
        assertEquals(pair.wakeMac,moved.wakeMac);assertEquals(pair.wakeBroadcast,moved.wakeBroadcast);assertEquals(pair.wakeManual,moved.wakeManual)
        assertThrows(IllegalArgumentException::class.java){Pairing.parse(qr()).relocated(next)}
        assertThrows(IllegalArgumentException::class.java){pair.relocated("8.8.8.8")}
        assertThrows(IllegalArgumentException::class.java){Pairing.parse(qr("c".repeat(64),origin="https://$host:3")).relocated(next)}
    }
    @Test fun discoverySubnetRejectsForeignSelfRouterAndBroadcastAddresses() {
        val lan=ReconnectSubnet("192.168.58.100",24,setOf("192.168.58.1"))
        assertTrue(lan.allows(host))
        assertTrue(lan.allows(next))
        assertTrue(lan.containsHost("192.168.58.100")) // Old PC IP might be reassigned to the phone.
        assertFalse(lan.allows("192.168.58.100"))
        for(bad in listOf("192.168.59.13","192.168.58.0","192.168.58.1","192.168.58.100","192.168.58.255","8.8.8.8","192.168.058.12")) assertFalse(bad,lan.allows(bad))
        assertFalse(ReconnectSubnet("192.168.58.100",15,emptySet()).allows(host))
        assertFalse(ReconnectSubnet("192.168.58.100",31,emptySet()).allows(host))
    }

    @Test fun connectionCommitRevertsIfEpochOrNetworkChangesDuringSave() {
        var valid=true
        var persisted=host
        assertFalse(commitRecovered({valid},{persisted=next;valid=false},{persisted=host}))
        assertEquals(host,persisted)
        assertFalse(commitRecovered({false},{fail("Unexpected write")},{fail("Unexpected rollback")}))
        assertTrue(commitRecovered({true},{persisted=next},{fail("Unexpected rollback")}))
        assertEquals(next,persisted)
    }

}
