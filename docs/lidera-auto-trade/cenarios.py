"""Exemplos isolados de uma conta sintética, sem rede ou persistência."""
from decimal import Decimal as D
import unittest

class Ordem:
    def __init__(self):
        self.estado="NOVA"
        self.reserva=D("0")
        self.debito=D("0")
        self.fills=set()
        self.envios=0

    def enviar_com_timeout(self):
        if self.estado!="NOVA":
            return
        self.reserva=D("20")
        self.envios+=1
        self.estado="INCERTA"

    def preencher(self,negocio,qtd):
        if negocio in self.fills:
            return
        valor=D(qtd)*10
        if valor<=0 or valor>self.reserva:
            raise ValueError("volume incompatível")
        self.fills.add(negocio)
        self.reserva-=valor
        self.debito+=valor
        self.estado="PARCIAL" if self.reserva else "PREENCHIDA"

class Exemplos(unittest.TestCase):
    def setUp(self):
        self.o=Ordem()
        self.o.enviar_com_timeout()

    def test_timeout(self):
        self.o.enviar_com_timeout()
        self.assertEqual((self.o.envios,self.o.reserva),(1,20))

    def test_duplicata(self):
        for _ in range(2):
            self.o.preencher("T1","0.5")
        self.assertEqual((self.o.debito,self.o.reserva),(5,15))

    def test_parciais(self):
        self.o.preencher("T1","0.5")
        self.o.preencher("T2","1.5")
        self.assertEqual((self.o.estado,self.o.reserva),("PREENCHIDA",0))

    def test_excesso(self):
        with self.assertRaises(ValueError):
            self.o.preencher("T1","2.1")
        self.assertEqual(self.o.debito,0)

    def test_lote(self):
        def valido(q):
            return D(q)%D("0.005")==0 and D(q)*D("100")>=D("10")
        self.assertTrue(valido("0.100"))
        self.assertFalse(valido("0.101"))
        self.assertFalse(valido("0.095"))

    def test_sem_futuro(self):
        def media(dados,agora):
            janela=[v for tempo,v,fechado in dados if fechado and tempo<=agora][-3:]
            return sum(janela)/3 if len(janela)==3 else None
        dados=[(1,1,True),(2,2,True),(3,3,True),(3,99,False),(4,400,True)]
        self.assertIsNone(media(dados,2))
        self.assertEqual(media(dados,3),2)

if __name__=="__main__":
    unittest.main(verbosity=2)
