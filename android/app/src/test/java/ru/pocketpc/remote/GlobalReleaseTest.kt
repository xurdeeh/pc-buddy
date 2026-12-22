package ru.pocketpc.remote

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.net.URI
import java.io.*
import java.security.*
import java.security.cert.Certificate
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.util.Base64
import javax.net.ssl.HttpsURLConnection

class GlobalReleaseTest {
    private val digest="ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    private val keys=KeyPairGenerator.getInstance("EC").apply{initialize(ECGenParameterSpec("secp256r1"))}.generateKeyPair()
    private fun sec1(k:KeyPair)= (k.public as ECPublicKey).w.let{"04"+it.affineX.toString(16).padStart(64,'0')+it.affineY.toString(16).padStart(64,'0')}
    private val payload=JSONObject().put("schema",1).put("product","pocket-pc-remote").put("version","1.2.1").put("version_code",4)
        .put("windows",JSONObject().put("size",3L).put("sha256",digest)).put("android",JSONObject().put("size",3L).put("sha256",digest)).toString().toByteArray()
    private fun envelope():JSONObject{val sign=Signature.getInstance("SHA256withECDSAinP1363Format").apply{initSign(keys.private);update(payload)}.sign()
        return JSONObject().put("payload",Base64.getEncoder().encodeToString(payload)).put("signature",Base64.getEncoder().encodeToString(sign))}
    @Test fun exactPublisherAndContents(){val ok=envelope();assertEquals(4L,Publisher.info(ok.toString().toByteArray(),sec1(keys)).code)
        val changed=String(payload).replace("1.2.1","1.2.2").toByteArray();ok.put("payload",Base64.getEncoder().encodeToString(changed));assertThrows(IllegalArgumentException::class.java){Publisher.info(ok.toString().toByteArray(),sec1(keys))}
    }
    private class Resp(u:URI,val status:Int,val bytes:ByteArray,val location:String?=null):HttpsURLConnection(u.toURL()){
        override fun getResponseCode()=status;override fun getInputStream()=ByteArrayInputStream(bytes)
        override fun getContentLengthLong()=bytes.size.toLong();override fun getHeaderField(name:String?)=if(name.equals("Location",true))location else null
        override fun connect(){};override fun disconnect(){};override fun usingProxy()=false
        override fun getCipherSuite()="TLS";override fun getLocalCertificates():Array<Certificate>?=null;override fun getServerCertificates():Array<Certificate> = emptyArray()
    }
    @Test fun publicChannelWorksWithoutPairAndDoesNotTransmitBearer(){
        val e=envelope().toString().toByteArray();val got=mutableListOf<Resp>()
        val f=PublicFeed("https://github.com/example/project/releases/latest/download/",sec1(keys)){u->
            val result=if(u.host=="github.com")Resp(u,302,byteArrayOf(),"https://release-assets.githubusercontent.com/original"+u.path.substringAfterLast('/')) else Resp(u,200,if(u.path.endsWith("latest.json"))e else "abc".toByteArray())
            got+=result;result
        }
        val info=f.latest()!!;val file=File.createTempFile("pc-buddy-pub-",".apk");try{f.download(info,file);assertEquals("abc",file.readText())}finally{file.delete()}
        assertEquals(4,got.size);assertTrue(got.all{it.url.protocol=="https" && it.getRequestProperty("Authorization")==null && !it.instanceFollowRedirects})
        val no=PublicFeed("https://example.com/releases/",sec1(keys)){u->Resp(u,404,byteArrayOf())};assertNull(no.latest())
    }
    @Test fun projectScopedRedirects(){
        var count=0;val env=envelope().toString().toByteArray()
        val f=PublicFeed("https://github.com/example/project/releases/latest/download/",sec1(keys)){u->
            count++;if(count==1)Resp(u,302,byteArrayOf(),"/example/project/releases/download/v1.2.1/latest.json")else Resp(u,200,env)
        };assertEquals(4L,f.latest()!!.code)
        for(loc in listOf("https://github.com/example/other/releases/download/v1.2.1/latest.json","https://github-releases.githubusercontent.com/file")){
            count=0;val no=PublicFeed("https://github.com/example/project/releases/latest/download/",sec1(keys)){u->count++;Resp(u,302,byteArrayOf(),loc)}
            assertThrows(IllegalArgumentException::class.java){no.latest()};assertEquals(1,count)
        }
    }
    @Test fun rejectsUnexpectedSourceBeforeContact(){var count=0;val f=PublicFeed("https://github.com/example/project/releases/latest/download/",sec1(keys)){u->count++;Resp(u,302,byteArrayOf(),"https://unrelated.invalid/release")}
        assertThrows(IllegalArgumentException::class.java){f.latest()};assertEquals(1,count)
    }
}
