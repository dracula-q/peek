package main

type Server struct {
	Name string
}

func NewServer() *Server {
	return &Server{Name: "peek"}
}

func (s *Server) Start() {}

func main() {}
